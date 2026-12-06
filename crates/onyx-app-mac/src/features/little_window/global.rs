//! Global shortcuts (`shortcuts.global_enabled`): "Bring Onyx to the front" and "New tab from
//! any app" work while another app is in front. Their keys are the user's bindings (Settings,
//! Shortcuts); Carbon's hotkeys, as for the Little window, need no Accessibility permission.

use std::cell::RefCell;

use onyx_browser::little::Hotkey;
use onyx_core::shortcuts::{Action, Binding};

use super::hotkey::{self, Registration};
use crate::context::AppContext;

/// The global actions and their Carbon ids (1 is the Little window's).
const GLOBAL: [(Action, u32); 2] = [(Action::GlobalShowOnyx, 2), (Action::GlobalNewTab, 3)];

/// A binding as a hotkey, if it can be one (it has a key, and Command or Control).
pub fn hotkey_of(b: &Binding) -> Option<Hotkey> {
    if b.key == '\0' {
        return None;
    }
    let h = Hotkey { key: b.key, cmd: b.cmd, ctrl: b.ctrl, opt: b.opt, shift: b.shift };
    h.validate().ok()?;
    hotkey::keycode(h.key)?;
    Some(h)
}

/// The (id, hotkey) pairs that should be registered: none when off.
pub fn wanted(enabled: bool, bindings: &[(Action, Binding)]) -> Vec<(u32, Hotkey)> {
    if !enabled {
        return Vec::new();
    }
    GLOBAL
        .iter()
        .filter_map(|(a, id)| {
            let (_, b) = bindings.iter().find(|(x, _)| x == a)?;
            Some((*id, hotkey_of(b)?))
        })
        .collect()
}

struct Live {
    id: u32,
    key: Hotkey,
    /// `None` under the self-test, which must not take keys from the system.
    _reg: Option<Registration>,
}

thread_local! {
    static LIVE: RefCell<Vec<Live>> = const { RefCell::new(Vec::new()) };
}

/// Brings the registered hotkeys in line with the setting and the user's bindings. A shortcut
/// another app owns says so in a toast; the others stay.
pub fn apply(cx: &AppContext) {
    let enabled = cx
        .settings
        .borrow()
        .value_json("shortcuts.global_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let want = wanted(enabled, &crate::features::settings_ui::shortcuts::current(cx));
    let mut failed = None;
    LIVE.with(|live| {
        let mut live = live.borrow_mut();
        // Drop what is no longer wanted or has a new key; keep what is unchanged.
        live.retain(|l| want.iter().any(|(id, k)| *id == l.id && *k == l.key));
        for (id, key) in want {
            if live.iter().any(|l| l.id == id) {
                continue;
            }
            let reg = if crate::features::self_test::instant() {
                Ok(None)
            } else {
                hotkey::register_id(&key, id).map(Some)
            };
            match reg {
                Ok(_reg) => live.push(Live { id, key, _reg }),
                Err(e) => failed = Some(e),
            }
        }
    });
    if let Some(e) = failed
        && let Some(b) = crate::features::window::browser()
    {
        b.toast(e.message());
    }
}

/// A global hotkey with Carbon id `id` was pressed.
pub fn fire(cx: &AppContext, id: u32) {
    let Some(action) = GLOBAL.iter().find(|(_, i)| *i == id).map(|(a, _)| *a) else { return };
    let Some(b) = crate::features::window::for_context(cx).or_else(crate::features::window::browser) else {
        return;
    };
    crate::show_window(&b.window);
    objc2_app_kit::NSApplication::sharedApplication(cx.mtm).activate();
    if action == Action::GlobalNewTab {
        crate::features::command_bar::open_bar();
    }
}

/// Unregisters everything (quit).
pub fn clear() {
    LIVE.with(|l| l.borrow_mut().clear());
}

/// Self-test hook: the Carbon ids registered now.
pub fn test_ids() -> Vec<u32> {
    LIVE.with(|l| l.borrow().iter().map(|l| l.id).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::shortcuts::Registry;

    #[test]
    fn nothing_is_wanted_while_off_and_both_while_on() {
        let b = Registry::defaults().bindings().to_vec();
        assert!(wanted(false, &b).is_empty());
        let on = wanted(true, &b);
        assert_eq!(on.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [2, 3]);
        assert!(on.iter().all(|(_, k)| k.cmd || k.ctrl));
    }

    #[test]
    fn an_unbound_or_unusable_action_is_left_out() {
        let none = Binding { key: '\0', cmd: false, opt: false, ctrl: false, shift: false };
        let opt_only = Binding { key: 'k', cmd: false, opt: true, ctrl: false, shift: false };
        let mut b = Registry::defaults().bindings().to_vec();
        for (a, bind) in b.iter_mut() {
            if *a == Action::GlobalShowOnyx {
                *bind = none;
            }
            if *a == Action::GlobalNewTab {
                *bind = opt_only;
            }
        }
        assert!(wanted(true, &b).is_empty());
    }
}
