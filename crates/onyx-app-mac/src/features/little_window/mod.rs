//! Step 12: the Little window, links from other apps, and synced windows.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-12.md`.

mod bar;
mod panel;

use std::sync::OnceLock;

use objc2_app_kit::NSEventModifierFlags;
use onyx_browser::little::{self, LittleKeys};
use onyx_core::shortcuts::{Action, Registry as Shortcuts};
use onyx_settings::Registry as Settings;

use crate::context::AppContext;
use crate::features::{Feature, MenuItem};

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

pub(crate) fn float_over_fullscreen(cx: &AppContext) -> bool {
    KEYS.get()
        .is_none_or(|k| cx.settings.borrow().get(&k.float_over_fullscreen))
}

/// A Little window was made and is about to be shown.
pub(crate) fn on_opened(_l: &panel::Little) {}

/// A Little window closed and its page is gone.
pub(crate) fn on_closed(_l: &panel::Little) {}

impl Feature for LittleWindow {
    fn register_settings(&self, settings: &mut Settings) {
        let keys = little::register(settings);
        let _ = KEYS.set(keys);
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        let (key, modifiers) = menu_key(Action::NewLittleWindow);
        vec![MenuItem {
            menu: "File",
            title: "New Little window".to_string(),
            key,
            modifiers,
            action: "little.new",
        }]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        match action {
            "little.new" => {
                open(cx, None);
                true
            }
            _ => false,
        }
    }
}
