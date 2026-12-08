//! The window list as the sync logic sees it: one `WindowSet`, kept in step with the app's
//! windows through the `WindowEvent` hooks, plus the per-window selection, the unsynced
//! windows' save and restore, and the badge an unsynced window shows.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSImage, NSImageScaling, NSImageView, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, ns_string};
use onyx_browser::windows::{WindowId, WindowKind, WindowSet};
use onyx_core::device::UnsyncedTab;
use onyx_core::model::{Parent, SidebarSection};
use uuid::Uuid;

use super::handoff::Real;
use crate::context::AppContext;
use crate::features::window::{Browser, SyncKind, find, windows};
use crate::features::{PageGate, WindowEvent};

#[derive(Default)]
struct State {
    set: WindowSet,
    /// Sync window id to `Browser` id.
    ids: HashMap<WindowId, u64>,
    /// The synced window that was key last.
    front: Option<WindowId>,
    /// Windows that have not been key yet: they adopt what the shared controller shows.
    fresh: HashSet<WindowId>,
    restored: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn browser_of(cx: &AppContext) -> Option<Rc<Browser>> {
    windows()
        .into_iter()
        .find(|b| Retained::as_ptr(&b.cx.window) == Retained::as_ptr(&cx.window))
}

fn id_of(b: &Browser) -> Option<WindowId> {
    STATE.with(|s| {
        s.borrow()
            .ids
            .iter()
            .find(|(_, bid)| **bid == b.id)
            .map(|(w, _)| *w)
    })
}

fn real() -> Real {
    Real(STATE.with(|s| s.borrow().ids.clone()))
}

/// Runs `f` on the window set with the state released, so hooks it triggers don't re-enter.
fn with_set<R>(f: impl FnOnce(&mut WindowSet) -> R) -> R {
    let mut set = STATE.with(|s| std::mem::take(&mut s.borrow_mut().set));
    let r = f(&mut set);
    STATE.with(|s| s.borrow_mut().set = set);
    r
}

pub fn on_window_event(cx: &AppContext, event: WindowEvent, restore: bool) {
    let Some(b) = browser_of(cx) else { return };
    match event {
        WindowEvent::Opened => opened(cx, &b, restore),
        WindowEvent::BecameKey => became_key(&b),
        WindowEvent::WillClose => will_close(&b),
    }
}

fn opened(cx: &AppContext, b: &Rc<Browser>, restore: bool) {
    let (space, selected) = {
        let c = b.controller.borrow();
        (c.current_space(), c.selected())
    };
    let first = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let id = s.set.open(b.sync, space);
        if b.sync == SyncKind::Synced {
            s.set.set_selected(id, selected);
        }
        s.ids.insert(id, b.id);
        s.fresh.insert(id);
        b.sync == SyncKind::Synced && !std::mem::replace(&mut s.restored, true)
    });
    // The first window reopens the unsynced windows of the last session, if the user wants that.
    if first && restore {
        let me = b.id;
        DispatchQueue::main().exec_async(move || {
            if let Some(b) = find(me) {
                restore_unsynced(&b.cx);
            }
        });
    }
    let _ = cx;
}

fn became_key(b: &Rc<Browser>) {
    let Some(id) = id_of(b) else { return };
    if b.sync != SyncKind::Synced {
        with_set(|set| set.focus(id));
        return;
    }
    crate::context::set_context(b.cx.clone());
    let (from, fresh) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        (s.front, s.fresh.remove(&id))
    });
    let current = {
        let c = b.controller.borrow();
        (c.selected(), c.current_space())
    };
    let target = with_set(|set| {
        set.focus(id);
        if fresh {
            // A window that was never in front shows what the shared controller shows now.
            set.set_selected(id, current.0);
            set.set_space(id, current.1);
            if let Some(f) = from.filter(|&f| f != id) {
                set.set_selected(f, current.0);
                set.set_space(f, current.1);
            }
            None
        } else {
            super::swap(set, from, id, current)
        }
    });
    STATE.with(|s| s.borrow_mut().front = Some(id));
    if let Some((space, selected)) = target {
        let mut c = b.controller.borrow_mut();
        let has_space = c.tree().space(space).is_some();
        if has_space && c.current_space() != space {
            let _ = c.switch_space(space);
        }
        if let Some(tab) = selected.filter(|t| c.tree().item(*t).is_some()) {
            let _ = c.select(tab);
        }
    }
    // Takes the page from the window that holds it (the gate moves it) and shows it.
    b.show_selected_gated(false);
}

fn will_close(b: &Rc<Browser>) {
    let Some(id) = id_of(b) else { return };
    let mut api = real();
    with_set(|set| {
        if b.sync == SyncKind::Synced {
            super::closing(&mut api, set, id);
        } else {
            set.close(id);
        }
    });
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.ids.remove(&id);
        s.fresh.remove(&id);
        if s.front == Some(id) {
            s.front = None;
        }
    });
}

pub fn page_gate(cx: &AppContext, tab: Uuid) -> PageGate {
    let Some(b) = browser_of(cx) else {
        return PageGate::Allow;
    };
    let Some(id) = id_of(&b) else {
        return PageGate::Allow;
    };
    let key = b.window.isKeyWindow();
    let other = windows()
        .iter()
        .any(|o| o.id != b.id && o.window.isKeyWindow());
    let mut api = real();
    with_set(|set| super::gate(&mut api, set, id, tab, key, other))
}

// MARK: - Unsynced windows: save and restore

/// An unsynced window's tabs as address and title (the selected one flagged).
pub(crate) fn tabs_of(b: &Browser) -> Vec<UnsyncedTab> {
    let c = b.controller.borrow();
    let selected = c.selected();
    let parent = Parent::Tabs {
        space_id: c.current_space(),
    };
    c.tree()
        .children(&parent)
        .into_iter()
        .filter_map(|i| {
            Some(UnsyncedTab {
                url: i.url()?.clone(),
                title: i.display_title().to_string(),
                selected: selected == Some(i.id),
            })
        })
        .collect()
}

/// On quit: the open unsynced windows are written (or, with the setting off, none are).
pub fn save_unsynced(restore: bool) {
    let Some(primary) = windows()
        .into_iter()
        .find(|b| b.sync == SyncKind::Synced && crate::features::window::persists(b.kind))
    else {
        return;
    };
    let open: Vec<(WindowKind, Vec<UnsyncedTab>)> = windows()
        .iter()
        .filter(|b| b.sync != SyncKind::Private)
        .map(|b| (b.sync, tabs_of(b)))
        .collect();
    let records = super::records(&open, restore);
    let mut c = primary.controller.borrow_mut();
    c.set_unsynced_records(records);
    c.flush();
}

fn restore_unsynced(cx: &AppContext) {
    let Some(primary) = browser_of(cx) else { return };
    let saved = primary.controller.borrow().unsynced_records();
    let restore = super::super::restore_unsynced(cx);
    for tabs in super::restorable(&saved, restore) {
        let Some(w) = crate::features::window::open_window(SyncKind::Unsynced, None) else {
            continue;
        };
        let mut chosen = None;
        for t in &tabs {
            let mut c = w.controller.borrow_mut();
            if c.new_tab(t.url.clone(), &t.title, SidebarSection::Tabs).is_ok() && t.selected {
                chosen = c.selected();
            }
        }
        if let Some(tab) = chosen {
            let _ = w.controller.borrow_mut().select(tab);
        }
    }
    // What was restored is consumed; the next quit writes what is open then.
    primary.controller.borrow_mut().set_unsynced_records(Vec::new());
    primary.window.makeKeyAndOrderFront(None);
}

// MARK: - The unsynced badge

define_class!(
    /// Lets every click through, and keeps its icon in the top right corner.
    // SAFETY: NSView may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxUnsyncedBadge"]
    pub struct BadgeHost;

    impl BadgeHost {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }

        #[unsafe(method(resizeSubviewsWithOldSize:))]
        fn resize_subviews(&self, _old: NSSize) {
            let bounds = self.bounds();
            if let Some(icon) = self.subviews().firstObject() {
                icon.setFrame(NSRect::new(
                    NSPoint::new(bounds.size.width - 28.0, bounds.size.height - 28.0),
                    NSSize::new(18.0, 18.0),
                ));
            }
        }
    }
);

/// A small "Unsynced window" badge at the page's top right, for an unsynced window only.
pub fn badge(cx: &AppContext) -> Vec<Retained<NSView>> {
    let Some(b) = browser_of(cx) else {
        return Vec::new();
    };
    if b.sync != SyncKind::Unsynced {
        return Vec::new();
    }
    b.window
        .setAccessibilityLabel(Some(ns_string!("Onyx, unsynced window")));
    let mtm: MainThreadMarker = cx.mtm;
    let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        ns_string!("rectangle.on.rectangle.slash"),
        Some(ns_string!("Unsynced window")),
    ) else {
        return Vec::new();
    };
    // SAFETY: NSView's initialiser.
    let host: Retained<BadgeHost> =
        unsafe { msg_send![BadgeHost::alloc(mtm), initWithFrame: NSRect::ZERO] };
    let icon = NSImageView::imageViewWithImage(&image, mtm);
    icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    icon.setAccessibilityLabel(Some(ns_string!("Unsynced window")));
    icon.setToolTip(Some(ns_string!("Unsynced window")));
    host.addSubview(&icon);
    host.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    vec![Retained::into_super(host)]
}
