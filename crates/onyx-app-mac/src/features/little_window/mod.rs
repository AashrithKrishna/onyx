//! Step 12: the Little window, links from other apps, and synced windows.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-12.md`.

mod bar;
mod default_browser;
mod external;
mod focus;
mod hotkey;
pub(crate) mod global;
mod panel;

/// An open Little window by id (the self-test measures its views).
pub(crate) fn window(id: uuid::Uuid) -> Option<std::rc::Rc<panel::Little>> {
    panel::get(id)
}
mod promote;
mod router;
pub mod sync;

use std::sync::OnceLock;

use objc2_app_kit::NSEventModifierFlags;
use onyx_browser::little::{self, LittleKeys};
use onyx_browser::windows::{self, SyncKeys, new_window_kind};
use onyx_core::shortcuts::{Action, Registry as Shortcuts};
use onyx_settings::Registry as Settings;

use crate::context::AppContext;
use crate::features::{Feature, MenuItem, PageGate, WindowEvent};

pub use panel::open;

pub struct LittleWindow;

pub static FEATURE: LittleWindow = LittleWindow;

static KEYS: OnceLock<LittleKeys> = OnceLock::new();
static SYNC_KEYS: OnceLock<SyncKeys> = OnceLock::new();

/// `sync.enabled` and `sync.link_in_unsynced`.
pub(crate) fn sync_flags(cx: &AppContext) -> (bool, bool) {
    match SYNC_KEYS.get() {
        Some(k) => {
            let s = cx.settings.borrow();
            (s.get(&k.enabled), s.get(&k.link_in_unsynced))
        }
        None => (true, true),
    }
}

/// The kind "New window" (or, inverted, "New unsynced window") makes now.
pub(crate) fn new_kind(cx: &AppContext, invert: bool) -> crate::features::window::SyncKind {
    match SYNC_KEYS.get() {
        Some(k) => {
            let s = cx.settings.borrow();
            new_window_kind(s.get(&k.enabled), s.get(&k.prefer_unsynced), invert)
        }
        None => new_window_kind(true, false, invert),
    }
}

/// A shortcut's key equivalent and modifiers for a menu item (empty for an unbound action).
fn menu_key(action: Action) -> (String, NSEventModifierFlags) {
    let defaults = Shortcuts::defaults();
    let Some((_, b)) = defaults.bindings().iter().find(|(a, _)| *a == action) else {
        return (String::new(), NSEventModifierFlags::empty());
    };
    let mut mask = NSEventModifierFlags::empty();
    for (on, flag) in [
        (b.cmd, NSEventModifierFlags::Command),
        (b.opt, NSEventModifierFlags::Option),
        (b.ctrl, NSEventModifierFlags::Control),
        (b.shift, NSEventModifierFlags::Shift),
    ] {
        if on {
            mask |= flag;
        }
    }
    (b.key.to_string(), mask)
}

/// `little.width` and `little.height` in points, clamped.
pub(crate) fn size(cx: &AppContext) -> (f64, f64) {
    match KEYS.get() {
        Some(k) => k.size(&cx.settings.borrow()),
        None => (860.0, 620.0),
    }
}

/// `session.restore_unsynced_windows`: reopen unsynced windows at launch (off by default).
pub(crate) fn restore_unsynced(cx: &AppContext) -> bool {
    SYNC_KEYS
        .get()
        .is_some_and(|k| cx.settings.borrow().get(&k.restore_unsynced))
}

/// Where links from other apps go; `None` before the keys are registered.
pub(crate) fn external_target(cx: &AppContext) -> Option<little::ExternalTarget> {
    KEYS.get()
        .map(|k| little::external_target(k, &cx.settings.borrow()))
}

pub(crate) fn float_over_fullscreen(cx: &AppContext) -> bool {
    KEYS.get()
        .is_none_or(|k| cx.settings.borrow().get(&k.float_over_fullscreen))
}

/// A Little window was made and is about to be shown.
pub(crate) fn on_opened(_l: &panel::Little) {}

/// A Little window closed and its page is gone. `key_at_close`: it was the key window.
pub(crate) fn on_closed(l: &panel::Little, key_at_close: bool) {
    focus::restore(
        l.previous.borrow().as_ref(),
        key_at_close,
        l.promoted.get(),
        panel::another_onyx_window_key(),
    );
}

/// The global hotkey was pressed: close the key Little window, else bring the newest forward,
/// else open a blank one.
pub(crate) fn on_hotkey(cx: &AppContext) {
    if let Some(l) = panel::key_window() {
        l.panel.close();
    } else if let Some(l) = panel::windows_open().last().and_then(|id| panel::get(*id)) {
        *l.previous.borrow_mut() = focus::capture();
        l.panel.makeKeyAndOrderFront(None);
    } else {
        open(cx, None);
    }
}

/// Registers (or drops) the hotkey from the saved settings.
fn apply_hotkey(cx: &AppContext) {
    let Some(k) = KEYS.get() else { return };
    let (enabled, setting) = {
        let s = cx.settings.borrow();
        (s.get(&k.hotkey_enabled), s.get(&k.hotkey))
    };
    hotkey::apply(cx, enabled, &setting);
}

/// "Open in new window" for a link: a window of the link kind, then a tab with the address.
fn open_link_in_new_window(cx: &AppContext, url: url::Url) {
    use crate::features::window::{SyncKind, open_window};
    let (enabled, link_unsynced) = sync_flags(cx);
    let kind = windows::link_window_kind(enabled, link_unsynced);
    if let Some(b) = open_window(kind, None).or_else(|| open_window(SyncKind::Synced, None)) {
        b.open_tab(url);
    }
}

impl Feature for LittleWindow {
    fn register_settings(&self, settings: &mut Settings) {
        let keys = little::register(settings);
        let _ = KEYS.set(keys);
        let _ = SYNC_KEYS.set(windows::register(settings));
    }

    fn install(&self, cx: &AppContext) {
        apply_hotkey(cx);
        global::apply(cx);
        // Cmd-Option-click (step 9's link router) opens the link in the Little window.
        crate::features::split_view::link_router::register(
            onyx_browser::click::ClickAction::LittleWindow,
            std::rc::Rc::new(|cx, click, _tab| {
                let action = format!("{}{}", router::LITTLE, click.url);
                crate::features::dispatch_action(cx, &action);
            }),
        );
    }

    fn on_external_urls(&self, cx: &AppContext, urls: &[url::Url]) -> bool {
        external::on_external_urls(cx, urls)
    }

    fn on_window_event(&self, cx: &AppContext, event: WindowEvent) {
        sync::windows::on_window_event(cx, event, restore_unsynced(cx));
        if event == WindowEvent::Opened {
            external::on_window_opened(cx);
        }
    }

    fn page_gate(&self, cx: &AppContext, tab: uuid::Uuid) -> PageGate {
        sync::windows::page_gate(cx, tab)
    }

    fn overlays(&self, cx: &AppContext) -> Vec<objc2::rc::Retained<objc2_app_kit::NSView>> {
        sync::windows::badge(cx)
    }

    fn on_quit(&self, cx: &AppContext) {
        hotkey::clear();
        global::clear();
        sync::windows::save_unsynced(restore_unsynced(cx));
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        let (key, modifiers) = menu_key(Action::NewLittleWindow);
        let item = |title: &str, action: Action, id: &'static str| {
            let (key, modifiers) = menu_key(action);
            MenuItem {
                menu: "File",
                title: title.to_string(),
                key,
                modifiers,
                action: id,
            }
        };
        vec![
            item("New window", Action::NewWindow, "window.new"),
            item(
                "New unsynced window",
                Action::NewUnsyncedWindow,
                "window.new_unsynced",
            ),
            MenuItem {
                menu: "File",
                title: "New Little window".to_string(),
                key,
                modifiers,
                action: "little.new",
            },
            // Cmd-Shift-P is handled by the panel itself, so it works only while one is key.
            MenuItem {
                menu: "File",
                title: "Promote to tab".to_string(),
                key: String::new(),
                modifiers: NSEventModifierFlags::empty(),
                action: "little.promote",
            },
            MenuItem {
                menu: "Onyx",
                title: default_browser::menu_title(default_browser::is_default()).to_string(),
                key: String::new(),
                modifiers: NSEventModifierFlags::empty(),
                action: default_browser::ACTION,
            },
        ]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        match action {
            "little.new" => {
                open(cx, None);
                true
            }
            "window.new" | "window.new_unsynced" => {
                crate::features::window::open_window(new_kind(cx, action == "window.new_unsynced"), None);
                true
            }
            "little.promote" => {
                if let Some(l) = panel::key_window() {
                    promote::to_tab(l.id, promote::PromoteTarget::SameWindow);
                }
                true
            }
            a if router::parse(a).is_some() => {
                match router::parse(a) {
                    Some(router::LinkAction::OpenInLittleWindow(url)) => {
                        open(cx, Some(url));
                    }
                    Some(router::LinkAction::OpenInNewWindow(url)) => {
                        open_link_in_new_window(cx, url);
                    }
                    None => {}
                }
                true
            }
            a if default_browser::on_action(a, || default_browser::request(cx)) => true,
            "settings.changed:shortcuts.global_enabled" => {
                global::apply(cx);
                false
            }
            a if a.starts_with("settings.changed:little.") => {
                apply_hotkey(cx);
                true
            }
            _ => false,
        }
    }
}
