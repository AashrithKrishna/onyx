//! Peek (Zen's Glance, Nook's layout): one card per window over the page area showing a link
//! in a fresh page in the opener's data store. It becomes a tab or a split, or goes with
//! nothing kept: no snapshot, no history entry, nothing on disk.

mod card;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::{StoreChoice, WebKitPage};
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::FEATURES;
use crate::features::window::{WindowKind, find, for_context};
use card::Overlay;

struct Open {
    url: Url,
    opener: Uuid,
    page: Rc<WebKitPage>,
}

thread_local! {
    static OVERLAYS: RefCell<HashMap<u64, Retained<Overlay>>> = RefCell::default();
    static OPEN: RefCell<HashMap<u64, Open>> = RefCell::default();
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PeekChange {
    Open,
    Close,
    Replace,
}

/// Nook: opening the URL Peek shows closes it; another URL replaces it.
pub(crate) fn toggle(shown: Option<&Url>, url: &Url) -> PeekChange {
    match shown {
        None => PeekChange::Open,
        Some(u) if u == url => PeekChange::Close,
        Some(_) => PeekChange::Replace,
    }
}

/// The opener's store: a private window's own, else its space's profile. `None` (the opener
/// is gone) means no Peek: a page never falls back to another store.
pub(crate) fn store_choice(
    private: Option<u64>,
    opener_space: Option<Uuid>,
    profile_of: impl Fn(Uuid) -> Uuid,
) -> Option<StoreChoice> {
    match private {
        Some(n) => Some(StoreChoice::Private(n)),
        None => opener_space.map(|s| StoreChoice::Profile(profile_of(s))),
    }
}

pub(crate) fn overlay(cx: &AppContext) -> Option<Retained<NSView>> {
    let b = for_context(cx)?;
    let o = Overlay::new(cx.mtm, b.id, b.content.bounds());
    OVERLAYS.with(|m| m.borrow_mut().insert(b.id, o.clone()));
    Some(Retained::into_super(o))
}

pub(crate) fn animation_ms(window: u64) -> f64 {
    find(window)
        .and_then(|b| super::link_router::peek_setting(&b.cx, |p, s| s.get(&p.animation_ms)))
        .unwrap_or(400) as f64
}

pub fn is_open(cx: &AppContext) -> bool {
    for_context(cx).is_some_and(|b| OPEN.with(|o| o.borrow().contains_key(&b.id)))
}

pub fn open(cx: &AppContext, url: Url, opener: Uuid) {
    // A doc is never shown in Peek.
    if crate::features::docs::is_doc_url(&url) || crate::features::docs::is_doc_tab(opener) {
        return;
    }
    let Some(b) = for_context(cx) else {
        return;
    };
    let shown = OPEN.with(|o| o.borrow().get(&b.id).map(|p| p.url.clone()));
    if toggle(shown.as_ref(), &url) == PeekChange::Close {
        return close(cx);
    }
    let choice = {
        let c = cx.controller.borrow();
        let tree = c.tree();
        let private = match b.kind {
            WindowKind::Private(n) => Some(n),
            WindowKind::Normal => None,
        };
        store_choice(private, tree.space_id_of(opener), |s| {
            tree.store_of(s).unwrap_or(s)
        })
    };
    let Some(choice) = choice else {
        return;
    };
    let store = crate::features::spaces::data_stores().get(&choice);
    let page = Rc::new(WebKitPage::with_store(cx.mtm, &store));
    // The opener's host and rule lists: blocking, permissions and downloads as in the opener.
    for f in FEATURES.iter().filter(|f| !crate::features::passwords::skip_in_overlay(**f)) {
        f.page_created(cx, opener, &page);
    }
    let window = b.id;
    page.set_event_sink(Box::new(move |event| on_page_event(window, event)));
    page.load(&url);
    let host = onyx_core::url_input::display(&url).host;
    let split_enabled = super::split::group_len(cx) < onyx_core::split::MAX_PANES;
    let Some(o) = OVERLAYS.with(|m| m.borrow().get(&window).cloned()) else {
        return;
    };
    // The card grows from the pointer.
    let from = {
        let screen = NSEvent::mouseLocation();
        let in_window = cx.window.convertPointFromScreen(screen);
        o.convertPoint_fromView(in_window, None)
    };
    o.show(&page.ns_view(), &host, split_enabled, from);
    OPEN.with(|m| m.borrow_mut().insert(window, Open { url, opener, page }));
}

fn on_page_event(window: u64, event: PageEvent) {
    match event {
        PageEvent::UrlChanged(u) => OPEN.with(|m| {
            if let Some(p) = m.borrow_mut().get_mut(&window) {
                p.url = u;
            }
        }),
        // A link that asks for a new window opens a tab beside the opener.
        PageEvent::OpenRequested { url } if matches!(url.scheme(), "http" | "https") => {
            let opener = OPEN.with(|m| m.borrow().get(&window).map(|p| p.opener));
            if let (Some(b), Some(opener)) = (find(window), opener) {
                let opened = b.controller.borrow_mut().open_from_link(opener, url);
                if let Ok(new) = opened {
                    let _ = b.controller.borrow_mut().select(new);
                }
            }
        }
        PageEvent::OpenExternal { url, clicked } => {
            if let Some(mtm) = objc2::MainThreadMarker::new() {
                crate::features::page_area::external::open(mtm, &url, clicked);
            }
        }
        _ => {}
    }
}

pub fn close(cx: &AppContext) {
    if let Some(b) = for_context(cx) {
        close_window(b.id);
    }
}

pub(crate) fn close_window(window: u64) {
    if let Some(o) = OVERLAYS.with(|m| m.borrow().get(&window).cloned()) {
        o.hide();
    }
    // Dropping the page ends it; nothing was ever written for it.
    OPEN.with(|m| m.borrow_mut().remove(&window));
    if let Some(b) = find(window) {
        b.focus_page();
    }
}

/// Turns Peek's live page into a tab beside the opener (no reload), returning the tab.
fn adopt(window: u64) -> Option<Uuid> {
    let b = find(window)?;
    let open = OPEN.with(|m| m.borrow_mut().remove(&window))?;
    if let Some(o) = OVERLAYS.with(|m| m.borrow().get(&window).cloned()) {
        o.hide();
    }
    let new = b
        .controller
        .borrow_mut()
        .open_from_link(open.opener, open.url.clone())
        .ok()?;
    b.adopt_page(new, open.page, open.url);
    Some(new)
}

/// "Open as tab" (also Cmd-O while Peek is open).
pub fn expand(cx: &AppContext) {
    if let Some(b) = for_context(cx) {
        expand_window(b.id);
    }
}

pub(crate) fn expand_window(window: u64) {
    if let (Some(new), Some(b)) = (adopt(window), find(window)) {
        let _ = b.controller.borrow_mut().select(new);
    }
}

/// "Open in split view": the page becomes a tab split with the tab shown before.
pub(crate) fn to_split_window(window: u64) {
    let Some(b) = find(window) else {
        return;
    };
    if super::split::group_len(&b.cx) >= onyx_core::split::MAX_PANES {
        return b.toast(super::split::FULL);
    }
    if let Some(new) = adopt(window) {
        super::split::split_with(&b.cx, new);
    }
}

/// Esc closes Peek and Cmd-Shift-O (the Open Peek in a tab shortcut) opens it as a tab, only while it is open in that window.
pub(crate) fn on_event(cx: &AppContext, event: &NSEvent) -> bool {
    if event.r#type() != NSEventType::KeyDown
        || !is_open(cx)
        || event.window(cx.mtm).is_none_or(|w| !std::ptr::eq(&*w, &*cx.window))
    {
        return false;
    }
    let keys = NSEventModifierFlags::Command
        | NSEventModifierFlags::Option
        | NSEventModifierFlags::Control
        | NSEventModifierFlags::Shift;
    let mods = event.modifierFlags() & keys;
    let base = crate::features::settings_ui::shortcuts::base_chars(event).unwrap_or_default();
    let pressed = onyx_core::shortcuts::Mods {
        cmd: mods.contains(NSEventModifierFlags::Command),
        opt: mods.contains(NSEventModifierFlags::Option),
        ctrl: mods.contains(NSEventModifierFlags::Control),
        shift: mods.contains(NSEventModifierFlags::Shift),
    };
    let wanted = crate::features::settings_ui::shortcuts::current(cx)
        .iter()
        .any(|(a, b)| *a == onyx_core::shortcuts::Action::ExpandPeek && onyx_core::shortcuts::matches(b, event.keyCode(), &base, pressed));
    if event.keyCode() == 53 && mods.is_empty() {
        close(cx);
        true
    } else if wanted {
        expand(cx);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn same_url_closes_peek() {
        let a = u("https://example.com/a");
        assert_eq!(toggle(None, &a), PeekChange::Open);
        assert_eq!(toggle(Some(&a), &a), PeekChange::Close);
    }

    #[test]
    fn other_url_replaces() {
        let (a, b) = (u("https://example.com/a"), u("https://example.com/b"));
        assert_eq!(toggle(Some(&a), &b), PeekChange::Replace);
    }

    #[test]
    fn peek_refuses_without_store() {
        let space = Uuid::from_u128(7);
        let profile = Uuid::from_u128(9);
        assert_eq!(store_choice(None, None, |_| profile), None);
        assert_eq!(
            store_choice(None, Some(space), |_| profile),
            Some(StoreChoice::Profile(profile))
        );
        // A private window always uses its own store, never a persistent one.
        assert_eq!(
            store_choice(Some(3), None, |_| profile),
            Some(StoreChoice::Private(3))
        );
    }
}
