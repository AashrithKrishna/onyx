//! Step 12: the Little window, links from other apps, and synced windows.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-12.md`.

mod bar;
mod default_browser;
mod external;
mod focus;
mod hotkey;
mod panel;

use std::sync::OnceLock;

use objc2_app_kit::NSEventModifierFlags;
use onyx_browser::little::{self, LittleKeys};
use onyx_core::shortcuts::{Action, Registry as Shortcuts};
use onyx_settings::Registry as Settings;

use crate::context::AppContext;
use crate::features::{Feature, MenuItem, WindowEvent};

pub use panel::{close, open, windows};

pub struct LittleWindow;

pub static FEATURE: LittleWindow = LittleWindow;

static KEYS: OnceLock<LittleKeys> = OnceLock::new();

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

impl Feature for LittleWindow {
    fn register_settings(&self, settings: &mut Settings) {
        let keys = little::register(settings);
        let _ = KEYS.set(keys);
    }

    fn install(&self, cx: &AppContext) {
        apply_hotkey(cx);
    }

    fn on_external_urls(&self, cx: &AppContext, urls: &[url::Url]) -> bool {
        external::on_external_urls(cx, urls)
    }

    fn on_window_event(&self, cx: &AppContext, event: WindowEvent) {
        if event == WindowEvent::Opened {
            external::on_window_opened(cx);
        }
    }

    fn on_quit(&self, _cx: &AppContext) {
        hotkey::clear();
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        let (key, modifiers) = menu_key(Action::NewLittleWindow);
        vec![
            MenuItem {
                menu: "File",
                title: "New Little window".to_string(),
                key,
                modifiers,
                action: "little.new",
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
            a if default_browser::on_action(a, || default_browser::request(cx)) => true,
            a if a.starts_with("settings.changed:little.") => {
                apply_hotkey(cx);
                true
            }
            _ => false,
        }
    }
}
