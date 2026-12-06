//! Switching space with the scroll wheel while a modifier key is held over the sidebar (Zen's
//! `scroll-modifier-key`), and the swipe's length and sensitivity settings.

use std::cell::RefCell;

use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventPhase, NSEventType};
use onyx_settings::{Info, Key, Registry, Widget};

use crate::context::AppContext;
use crate::features::window::for_context;

const MODIFIERS: &[(&str, &str)] = &[
    ("off", "Off"),
    ("ctrl", "Control"),
    ("alt", "Option"),
    ("shift", "Shift"),
    ("cmd", "Command"),
];

/// Points of trackpad travel for one space (a mouse wheel's line counts as a whole step).
const STEP: f64 = 12.0;
/// A second switch waits this long (seconds), as the pager's wheel paging does.
const COOLDOWN: f64 = 0.25;
/// A settle of this many milliseconds is the pager's spring response times 1250.
const MS_PER_RESPONSE: f64 = 1250.0;

struct Keys {
    modifier: Key<String>,
    duration_ms: Key<u64>,
    sensitivity: Key<f64>,
}

thread_local! {
    static KEYS: RefCell<Option<Keys>> = const { RefCell::new(None) };
    static WHEEL: RefCell<Wheel> = const { RefCell::new(Wheel { acc: 0.0, last: None }) };
}

pub fn register(reg: &mut Registry) {
    let modifier = reg.register(
        "spaces.scroll_modifier",
        "ctrl".to_string(),
        "Switch space by scrolling over the sidebar while holding",
        &["scroll", "wheel", "ctrl", "modifier", "spaces"],
    );
    reg.describe(
        "spaces.scroll_modifier",
        Info {
            tab: onyx_settings::tab_for("spaces."),
            widget: Widget::Popup(MODIFIERS),
            help: "Hold this key and scroll over the sidebar to move between spaces.",
            applied: true,
        },
    );
    let duration_ms = reg.register(
        "spaces.switch_duration_ms",
        250u64,
        "Space switch animation length (ms)",
        &["animation", "speed", "swipe", "settle"],
    );
    reg.describe(
        "spaces.switch_duration_ms",
        Info {
            tab: onyx_settings::tab_for("spaces."),
            widget: Widget::Stepper { min: 100.0, max: 800.0, step: 25.0 },
            help: "How long a swipe takes to settle on a space.",
            applied: true,
        },
    );
    let sensitivity = reg.register(
        "spaces.swipe_sensitivity",
        1.0f64,
        "Space swipe sensitivity",
        &["swipe", "delta", "speed", "trackpad"],
    );
    reg.describe(
        "spaces.swipe_sensitivity",
        Info {
            tab: onyx_settings::tab_for("spaces."),
            widget: Widget::Slider { min: 0.5, max: 2.0 },
            help: "How far the spaces move for each bit of finger travel.",
            applied: true,
        },
    );
    KEYS.with(|k| *k.borrow_mut() = Some(Keys { modifier, duration_ms, sensitivity }));
}

/// The spring response (seconds) and strip-per-finger ratio the two settings give.
pub fn tuning_for(duration_ms: u64, sensitivity: f64) -> (f64, f64) {
    (duration_ms as f64 / MS_PER_RESPONSE, onyx_core::pager::FINGER_SCALE * sensitivity)
}

/// Hands the pager the settings' length and sensitivity (it asks at the start of each swipe).
pub fn apply_tuning(cx: &AppContext) {
    let (ms, sens) = KEYS.with(|k| {
        k.borrow().as_ref().map_or((250, 1.0), |k| {
            let s = cx.settings.borrow();
            (s.get(&k.duration_ms), s.get(&k.sensitivity))
        })
    });
    let (response, scale) = tuning_for(ms, sens);
    onyx_core::pager::set_tuning(response, scale);
}

/// Whether `flags` holds exactly the modifier `key` names ("off" and unknown names: never).
pub fn modifier_matches(key: &str, flags: NSEventModifierFlags) -> bool {
    let want = match key {
        "ctrl" => NSEventModifierFlags::Control,
        "alt" => NSEventModifierFlags::Option,
        "shift" => NSEventModifierFlags::Shift,
        "cmd" => NSEventModifierFlags::Command,
        _ => return false,
    };
    let held = flags
        & (NSEventModifierFlags::Control
            | NSEventModifierFlags::Option
            | NSEventModifierFlags::Shift
            | NSEventModifierFlags::Command);
    held == want
}

/// Turns wheel movement into space steps.
pub struct Wheel {
    acc: f64,
    last: Option<f64>,
}

impl Wheel {
    /// Feeds one scroll (`dy` as AppKit reports it: positive up) at `time` seconds; `Some(true)`
    /// is a step to the next space, `Some(false)` to the previous.
    pub fn feed(&mut self, dy: f64, precise: bool, time: f64) -> Option<bool> {
        if self.last.is_some_and(|t| time - t < COOLDOWN) {
            return None;
        }
        self.acc += if precise { dy } else { dy * STEP };
        if self.acc.abs() < STEP {
            return None;
        }
        let forward = self.acc < 0.0;
        self.acc = 0.0;
        self.last = Some(time);
        Some(forward)
    }
}

/// The scroll event, if it is a modifier-scroll over a window's sidebar: switches space and
/// swallows it.
pub fn on_event(cx: &AppContext, event: &NSEvent) -> bool {
    if event.r#type() != NSEventType::ScrollWheel {
        return false;
    }
    let key = KEYS.with(|k| k.borrow().as_ref().map(|k| cx.settings.borrow().get(&k.modifier)));
    if !key.is_some_and(|k| modifier_matches(&k, event.modifierFlags())) {
        return false;
    }
    let Some(b) = for_context(cx) else { return false };
    if b.controller.borrow().is_private() {
        return false;
    }
    let over = event.window(cx.mtm).is_some_and(|w| std::ptr::eq(&*w, &*b.window)) && {
        let view = b.sidebar.view();
        let frame = view.convertRect_toView(view.bounds(), None);
        let p = event.locationInWindow();
        p.x >= frame.origin.x
            && p.x <= frame.origin.x + frame.size.width
            && p.y >= frame.origin.y
            && p.y <= frame.origin.y + frame.size.height
    };
    if !over {
        return false;
    }
    // Momentum after the fingers lift never switches again.
    if event.momentumPhase() == NSEventPhase::None {
        let natural = crate::features::pager::swipe_prefs(cx).1;
        let step = WHEEL.with(|w| w.borrow_mut().feed(event.scrollingDeltaY(), event.hasPreciseScrollingDeltas(), event.timestamp()));
        if let Some(forward) = step {
            let _ = switch(&b, forward != natural);
        }
    }
    true
}

/// One step; the haptic tick (when `ui.haptics` is on) goes with it.
pub fn switch(b: &crate::features::window::Browser, forward: bool) -> Result<(), onyx_core::model::TreeError> {
    let r = b.controller.borrow_mut().next_space(forward);
    crate::features::window::chrome::haptic();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_must_be_exactly_the_chosen_one() {
        let ctrl = NSEventModifierFlags::Control;
        assert!(modifier_matches("ctrl", ctrl));
        assert!(!modifier_matches("ctrl", ctrl | NSEventModifierFlags::Shift));
        assert!(!modifier_matches("ctrl", NSEventModifierFlags::empty()));
        assert!(!modifier_matches("off", ctrl));
        assert!(modifier_matches("alt", NSEventModifierFlags::Option | NSEventModifierFlags::CapsLock));
    }

    #[test]
    fn wheel_steps_once_per_cooldown_and_follows_direction() {
        let mut w = Wheel { acc: 0.0, last: None };
        // A mouse wheel line is a whole step; scrolling down goes forward.
        assert_eq!(w.feed(-1.0, false, 1.0), Some(true));
        // Within the cooldown: nothing.
        assert_eq!(w.feed(-1.0, false, 1.1), None);
        assert_eq!(w.feed(1.0, false, 1.4), Some(false));
        // A trackpad adds up small movements.
        assert_eq!(w.feed(-5.0, true, 2.0), None);
        assert_eq!(w.feed(-8.0, true, 2.01), Some(true));
    }

    #[test]
    fn settings_become_pager_tuning() {
        let (r, s) = tuning_for(250, 1.0);
        assert!((r - 0.2).abs() < 1e-9 && (s - onyx_core::pager::FINGER_SCALE).abs() < 1e-9);
        let (r, s) = tuning_for(500, 2.0);
        assert!((r - 0.4).abs() < 1e-9 && (s - 1.0).abs() < 1e-9);
    }
}
