//! Closing tabs in bulk: the "Closed N tabs" note with its undo hint, and the question asked
//! before one command closes several tabs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::MainThreadOnly;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn};
use objc2_foundation::{NSString, ns_string};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::{Browser, for_context};

/// A command closing this many tabs or more asks first (when `tabs.warn_close_many` is on).
pub const CONFIRM_AT: usize = 5;
/// Closes this close together count as one note.
const BURST: Duration = Duration::from_millis(600);

pub fn needs_confirm(count: usize, warn: bool) -> bool {
    warn && count >= CONFIRM_AT
}

pub fn closure_text(count: usize) -> String {
    if count <= 1 {
        "Tab closed".to_string()
    } else {
        format!("{count} tabs closed")
    }
}

/// Per window: the newest close seen, how many closes this burst, and when the burst last grew.
type Seen = (f64, usize, Option<Instant>);

thread_local! {
    static SEEN: RefCell<HashMap<u64, Seen>> = RefCell::new(HashMap::new());
}

fn newest_close(b: &Browser) -> Option<(f64, bool)> {
    let c = b.controller.borrow();
    c.device().closed.last().map(|e| (e.closed_at, e.ended_page.is_none()))
}

// Per window: the newest close from before the current burst of closes began.
thread_local! {
    static FLOOR: RefCell<HashMap<u64, f64>> = RefCell::new(HashMap::new());
}

/// A command is about to close tabs as one batch: its Undo takes back only those.
pub fn begin_batch(b: &Browser) {
    let floor = newest_close(b).map_or(f64::MIN, |(t, _)| t);
    FLOOR.with(|f| f.borrow_mut().insert(b.id, floor));
    SEEN.with(|s| {
        let mut s = s.borrow_mut();
        let seen = s.entry(b.id).or_insert((f64::MIN, 0, None));
        (seen.1, seen.2) = (0, Some(Instant::now()));
    });
}

/// The batch closed `n` tabs.
pub fn end_batch(b: &Browser, n: usize) {
    SEEN.with(|s| s.borrow_mut().entry(b.id).or_insert((f64::MIN, 0, None)).1 = n);
}

/// The toast's Undo: reopens the tabs the last burst of closes took (never more than it
/// counted), and nothing older.
pub fn undo_burst(b: &Browser) {
    let floor = FLOOR.with(|f| f.borrow().get(&b.id).copied()).unwrap_or(f64::MAX);
    let n = SEEN.with(|s| s.borrow_mut().get_mut(&b.id).map_or(1, |s| std::mem::take(&mut s.1).max(1)));
    for _ in 0..n {
        let newer = b.controller.borrow().device().closed.last().is_some_and(|e| e.closed_at > floor);
        if !newer {
            break;
        }
        let last = b.controller.borrow().device().closed.len() - 1;
        let _ = b.controller.borrow_mut().reopen_closed_at(last);
    }
}

/// Notes the closes already on the list, so only new ones speak.
pub fn init(cx: &AppContext) {
    let Some(b) = for_context(cx) else { return };
    let at = newest_close(&b).map_or(f64::MIN, |(t, _)| t);
    SEEN.with(|s| s.borrow_mut().insert(b.id, (at, 0, None)));
}

/// After a tree change: a close that is newer than any seen shows the note.
pub fn on_tree_changed(cx: &AppContext) {
    let Some(b) = for_context(cx) else { return };
    let Some((at, is_close)) = newest_close(&b) else { return };
    let count = SEEN.with(|s| {
        let mut s = s.borrow_mut();
        let seen = s.entry(b.id).or_insert((f64::MIN, 0, None));
        // Undo and Reopen show older entries: only a newer one is a close.
        if at <= seen.0 {
            return 0;
        }
        let before = seen.0;
        seen.0 = at;
        if !is_close {
            return 0;
        }
        let continues = seen.2.is_some_and(|t| t.elapsed() < BURST);
        if !continues {
            FLOOR.with(|f| f.borrow_mut().insert(b.id, before));
        }
        seen.1 = if continues { seen.1 + 1 } else { 1 };
        seen.2 = Some(Instant::now());
        seen.1
    });
    // A tab moved to another window is not a close to undo.
    if count > 0 && b.controller.borrow().prefs().closure_toast && !crate::features::shell::recent::moving() {
        b.toast_with_undo(&closure_text(count));
    }
}

/// Closes `ids`, after asking when there are enough of them to be a surprise.
pub fn close_many(b: &Browser, ids: Vec<Uuid>) {
    let ctl = b.controller.clone();
    let warn = ctl.borrow().prefs().warn_close_many;
    if !needs_confirm(ids.len(), warn) {
        return super::bar::close_all(&ctl, ids);
    }
    let alert = NSAlert::new(b.window.mtm());
    alert.setMessageText(&NSString::from_str(&format!("Close {} tabs?", ids.len())));
    alert.setInformativeText(ns_string!("Edit > Undo or the Library brings them back."));
    alert.addButtonWithTitle(&NSString::from_str(&format!("Close {} tabs", ids.len())));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    let handler = RcBlock::new(move |response: isize| {
        if response == NSAlertFirstButtonReturn {
            super::bar::close_all(&ctl, ids.clone());
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&b.window, Some(&handler));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_from_five_tabs_and_only_when_on() {
        assert!(!needs_confirm(4, true));
        assert!(needs_confirm(5, true));
        assert!(!needs_confirm(50, false));
    }

    #[test]
    fn the_note_counts_tabs() {
        assert!(closure_text(1).starts_with("Tab closed"));
        assert!(closure_text(7).starts_with("7 tabs closed"));
    }
}
