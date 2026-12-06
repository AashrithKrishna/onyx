//! The folder menu's "Options…" sheet: the filters, excluded repositories, refresh interval,
//! time range and item limit of one live folder (Zen's "Live Folder Options").

use std::cell::RefCell;
use std::collections::HashMap;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSControlStateValueOn, NSLayoutAttribute,
    NSPopUpButton, NSStackView, NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_live::{LiveKind, StoredOptions};
use uuid::Uuid;

use crate::context::AppContext;

const INTERVALS: [(u32, &str); 5] = [(5, "5 minutes"), (10, "10 minutes"), (30, "30 minutes"), (60, "Hour"), (180, "3 hours")];
const RANGES: [(u32, &str); 4] = [(0, "All time"), (1, "Last day"), (7, "Last week"), (30, "Last month")];

thread_local! {
    static CACHE: RefCell<Option<HashMap<Uuid, StoredOptions>>> = const { RefCell::new(None) };
}

fn with_all<R>(cx: &AppContext, f: impl FnOnce(&mut HashMap<Uuid, StoredOptions>) -> R) -> R {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        f(c.get_or_insert_with(|| onyx_live::load_all(&cx.data_dir)))
    })
}

/// The options folder `id` (of source `kind`) fetches with.
pub fn options_for(cx: &AppContext, id: Uuid, kind: &LiveKind) -> StoredOptions {
    with_all(cx, |m| m.get(&id).cloned()).unwrap_or_else(|| StoredOptions::for_kind(kind))
}

/// Forgets the options of folders that are gone.
pub fn prune_to(cx: &AppContext, folders: &std::collections::HashSet<Uuid>) {
    with_all(cx, |m| {
        if onyx_live::prune(m, folders)
            && let Err(e) = onyx_live::save_all(&cx.data_dir, m)
        {
            eprintln!("onyx: couldn't save live folder options: {e}");
        }
    });
}

/// Saves `o` for folder `id`.
pub fn set_options(cx: &AppContext, id: Uuid, o: StoredOptions) {
    with_all(cx, |m| {
        m.insert(id, o);
        if let Err(e) = onyx_live::save_all(&cx.data_dir, m) {
            eprintln!("onyx: couldn't save live folder options: {e}");
        }
    });
}

/// Which controls a source shows: (filters, drafts, excluded repos, time range).
fn shows(kind: &LiveKind) -> (bool, bool, bool, bool) {
    match kind {
        LiveKind::GithubPulls => (true, true, true, false),
        LiveKind::GithubIssues => (true, false, true, false),
        LiveKind::Feed(_) => (false, false, false, true),
        LiveKind::GithubNotifications | LiveKind::AsanaTasks => (false, false, false, false),
    }
}

fn check(mtm: MainThreadMarker, title: &str, on: bool) -> Retained<NSButton> {
    // SAFETY: a checkbox with no target or action, on the main thread.
    let b = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(title), None, None, mtm) };
    b.setState(if on { NSControlStateValueOn } else { 0 });
    b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    b
}

fn popup(mtm: MainThreadMarker, label: &str, items: &[(u32, &str)], current: u32) -> (Retained<NSView>, Retained<NSPopUpButton>) {
    let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    for (_, t) in items {
        p.addItemWithTitle(&NSString::from_str(t));
    }
    // Between two choices (an older value) the nearest one shows.
    let at = items.iter().position(|(v, _)| *v >= current).unwrap_or(items.len() - 1);
    p.selectItemAtIndex(at as isize);
    p.setAccessibilityLabel(Some(&NSString::from_str(label)));
    (row(mtm, label, &p), p)
}

fn row(mtm: MainThreadMarker, label: &str, control: &NSView) -> Retained<NSView> {
    let h = NSStackView::new(mtm);
    h.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    h.setSpacing(8.0);
    h.addArrangedSubview(&NSTextField::labelWithString(&NSString::from_str(label), mtm));
    h.addArrangedSubview(control);
    objc2::rc::Retained::into_super(h)
}

fn field(mtm: MainThreadMarker, label: &str, text: &str, width: f64) -> Retained<NSTextField> {
    let f = NSTextField::new(mtm);
    f.setStringValue(&NSString::from_str(text));
    f.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(width, 22.0)));
    f.setAccessibilityLabel(Some(&NSString::from_str(label)));
    f
}

/// Opens the sheet for folder `id`; saving refreshes it.
pub fn show(id: Uuid, kind: LiveKind) {
    let (Some(cx), Some(b)) = (crate::context::context(), crate::features::window::browser()) else { return };
    let mtm = cx.mtm;
    let cur = options_for(&cx, id, &kind);
    let (filters, drafts, excludes, range) = shows(&kind);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Live folder options"));
    alert.setInformativeText(&NSString::from_str("Choose what this folder lists and how often it checks."));
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(8.0);
    let mut boxes: Vec<Retained<NSButton>> = Vec::new();
    if filters {
        let mut items = vec![("Created by me", cur.author_me), ("Assigned to me", cur.assigned_me)];
        if kind == LiveKind::GithubPulls {
            items.push(("Review requested from me", cur.review_requested));
        }
        for (t, on) in items {
            let c = check(mtm, t, on);
            stack.addArrangedSubview(&c);
            boxes.push(c);
        }
    }
    let drafts_box = drafts.then(|| {
        let c = check(mtm, "Include drafts", cur.include_drafts);
        stack.addArrangedSubview(&c);
        c
    });
    let excl = excludes.then(|| {
        let f = field(mtm, "Excluded repositories", &cur.repo_excludes, 220.0);
        f.setPlaceholderString(Some(&NSString::from_str("owner/repo, owner/other")));
        stack.addArrangedSubview(&row(mtm, "Exclude repositories", &f));
        f
    });
    let range_popup = range.then(|| {
        let (r, p) = popup(mtm, "Time range", &RANGES, cur.range_days);
        stack.addArrangedSubview(&r);
        p
    });
    let max = field(mtm, "Item limit", &cur.max_items.to_string(), 50.0);
    stack.addArrangedSubview(&row(mtm, "Item limit", &max));
    let (r, interval) = popup(mtm, "Check every", &INTERVALS, cur.interval_mins);
    stack.addArrangedSubview(&r);
    let rows = boxes.len() + 3 + usize::from(drafts_box.is_some()) + usize::from(excl.is_some());
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(340.0, 30.0 * rows as f64)));
    alert.setAccessoryView(Some(&stack));
    for t in ["Save", "Cancel"] {
        let button = alert.addButtonWithTitle(&NSString::from_str(t));
        button.setAccessibilityLabel(Some(&NSString::from_str(t)));
    }
    let handler = RcBlock::new(move |response: isize| {
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let Some(cx) = crate::context::context() else { return };
        let on = |i: usize| boxes.get(i).is_some_and(|b| b.state() == NSControlStateValueOn);
        let mut o = cur.clone();
        if filters {
            o.author_me = on(0);
            o.assigned_me = on(1);
            o.review_requested = on(2);
            if !(o.author_me || o.assigned_me || o.review_requested) {
                if let Some(b) = crate::features::window::browser() {
                    b.toast("Turn on at least one filter");
                }
                return;
            }
        }
        if let Some(d) = &drafts_box {
            o.include_drafts = d.state() == NSControlStateValueOn;
        }
        if let Some(e) = &excl {
            o.repo_excludes = e.stringValue().to_string();
        }
        if let Some(p) = &range_popup {
            o.range_days = RANGES[p.indexOfSelectedItem().max(0) as usize].0;
        }
        o.max_items = max.stringValue().to_string().trim().parse().unwrap_or(o.max_items).clamp(1, 100);
        o.interval_mins = INTERVALS[interval.indexOfSelectedItem().max(0) as usize].0;
        set_options(&cx, id, o);
        super::refresh(id);
    });
    alert.beginSheetModalForWindow_completionHandler(&b.window, Some(&handler));
}
