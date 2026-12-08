//! Recently closed tabs and windows, reopening them, and moving tabs between windows.
//! Closed windows are remembered in memory only, never for private windows.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use onyx_core::device::UnsyncedTab;
use onyx_core::model::{Parent, SidebarSection};
use onyx_core::swift_codable::now;
use uuid::Uuid;

use crate::features::little_window::sync::windows::tabs_of;
use crate::features::window::{Browser, SyncKind, find, open_window, windows};

/// How many entries the Recently closed menu shows.
pub const MENU_LIMIT: usize = 10;

struct ClosedWindow {
    at: f64,
    sync: SyncKind,
    title: String,
    tabs: Vec<UnsyncedTab>,
}

thread_local! {
    static CLOSED_WINDOWS: RefCell<Vec<ClosedWindow>> = const { RefCell::new(Vec::new()) };
    /// Set while tabs move between windows: the closes that follow are not "closed" things.
    static MOVING: Cell<bool> = const { Cell::new(false) };
}

pub fn moving() -> bool {
    MOVING.get()
}

/// A line of the Recently closed menu.
#[derive(Clone, Debug, PartialEq)]
pub enum Recent {
    /// When it closed (its key: list positions shift while the menu is open).
    Tab(f64, String),
    /// When the window closed.
    Window(f64, String),
}

/// A normal window closed (called from `Browser::closed`).
pub fn window_closed(b: &Browser) {
    if b.sync == SyncKind::Private || moving() {
        return;
    }
    let tabs = if b.sync == SyncKind::Unsynced {
        tabs_of(b)
    } else {
        Vec::new()
    };
    // An unsynced window with nothing in it is not worth bringing back.
    if b.sync == SyncKind::Unsynced && tabs.is_empty() {
        return;
    }
    let title = tabs
        .iter()
        .find(|t| t.selected)
        .or(tabs.first())
        .map_or_else(|| "Window".to_owned(), |t| t.title.clone());
    CLOSED_WINDOWS.with(|c| {
        let mut c = c.borrow_mut();
        c.push(ClosedWindow {
            at: now(),
            sync: b.sync,
            title,
            tabs,
        });
        let extra = c.len().saturating_sub(MENU_LIMIT);
        c.drain(..extra);
    });
}

fn tab_title(e: &onyx_core::device::ClosedEntry) -> String {
    e.items.iter().find(|i| !i.is_folder()).map_or_else(
        || "Closed tabs".to_owned(),
        |i| i.display_title().to_string(),
    )
}

/// The newest closed tabs and windows first, at most `MENU_LIMIT`; windows are left out of
/// private windows' lists.
pub fn recent(b: &Browser) -> Vec<Recent> {
    let mut all: Vec<(f64, Recent)> = b
        .controller
        .borrow()
        .device()
        .closed
        .iter()
        .map(|e| (e.closed_at, Recent::Tab(e.closed_at, tab_title(e))))
        .collect();
    if b.sync != SyncKind::Private {
        CLOSED_WINDOWS.with(|c| {
            all.extend(
                c.borrow()
                    .iter()
                    .map(|w| (w.at, Recent::Window(w.at, w.title.clone()))),
            );
        });
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    all.into_iter().take(MENU_LIMIT).map(|(_, r)| r).collect()
}

pub fn reopen(b: &Browser, r: &Recent) {
    match r {
        Recent::Tab(at, _) => {
            let i = b
                .controller
                .borrow()
                .device()
                .closed
                .iter()
                .position(|e| e.closed_at == *at);
            if let Some(i) = i {
                let _ = b.controller.borrow_mut().reopen_closed_at(i);
            }
        }
        Recent::Window(at, _) => {
            let w = CLOSED_WINDOWS.with(|c| {
                let mut c = c.borrow_mut();
                let i = c.iter().position(|w| w.at == *at)?;
                Some(c.remove(i))
            });
            if let Some(w) = w {
                reopen_window(w);
            }
        }
    }
}

fn reopen_window(w: ClosedWindow) {
    let Some(new) = open_window(w.sync, None) else {
        return;
    };
    let mut chosen = None;
    for t in &w.tabs {
        let mut c = new.controller.borrow_mut();
        if c.new_tab(t.url.clone(), &t.title, SidebarSection::Tabs)
            .is_ok()
            && t.selected
        {
            chosen = c.selected();
        }
    }
    if let Some(tab) = chosen {
        let _ = new.controller.borrow_mut().select(tab);
    }
    new.window.makeKeyAndOrderFront(None);
}

/// Cmd-Shift-T: the newest closed thing, a window when that came last, else the last tab.
pub fn reopen_last(b: &Browser) {
    if let Some(r) = recent(b).first() {
        reopen(b, r);
    }
}

/// Windows tabs can move to from `from`: other windows with their own tab list, never
/// across private and normal.
pub fn move_targets(from: &Browser) -> Vec<Rc<Browser>> {
    windows()
        .into_iter()
        .filter(|w| {
            w.id != from.id
                && (w.sync == SyncKind::Private) == (from.sync == SyncKind::Private)
                && !Rc::ptr_eq(&w.controller, &from.controller)
        })
        .collect()
}

/// Moves `tab` of window `from` to window `to`, with its page, and shows it there.
pub fn move_tab(from: u64, to: u64, tab: Uuid) {
    let (Some(a), Some(b)) = (find(from), find(to)) else {
        return;
    };
    if !move_targets(&a).iter().any(|w| w.id == b.id) {
        return;
    }
    MOVING.set(true);
    crate::features::spaces::bar::move_tabs_into(&a, &b, &[tab]);
    MOVING.set(false);
    b.window.makeKeyAndOrderFront(None);
}

/// Window menu, "Merge all windows": every other window of the front window's kind sends its
/// tabs to it and closes. Never mixes private and normal.
pub fn merge_all(front: &Rc<Browser>) {
    let private = front.sync == SyncKind::Private;
    let others: Vec<_> = windows()
        .into_iter()
        .filter(|w| w.id != front.id && (w.sync == SyncKind::Private) == private)
        .collect();
    MOVING.set(true);
    for o in others {
        if !Rc::ptr_eq(&o.controller, &front.controller) {
            let ids: Vec<Uuid> = {
                let c = o.controller.borrow();
                let tabs = Parent::Tabs {
                    space_id: c.current_space(),
                };
                c.tree().children(&tabs).iter().map(|i| i.id).collect()
            };
            crate::features::spaces::bar::move_tabs_into(&o, front, &ids);
        }
        o.window.close();
    }
    MOVING.set(false);
}

/// Whether "Merge all windows" has anything to do from `front`.
pub fn can_merge(front: &Browser) -> bool {
    let private = front.sync == SyncKind::Private;
    windows()
        .iter()
        .any(|w| w.id != front.id && (w.sync == SyncKind::Private) == private)
}
