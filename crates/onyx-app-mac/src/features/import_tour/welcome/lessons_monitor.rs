//! Watches real input while the Spaces or Search lesson is showing: a two-finger sideways
//! swipe or the space shortcut, and Cmd-T. A matched key is swallowed, so Cmd-T never opens
//! the bar behind the tour.

use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventPhase, NSEventType};
use onyx_onboarding::lessons::{LessonInput, Phase};

/// The detector's view of an event; `None` for anything it doesn't watch.
pub fn input(event: &NSEvent) -> Option<LessonInput> {
    match event.r#type() {
        NSEventType::ScrollWheel => {
            let p = event.phase();
            let phase = if p.contains(NSEventPhase::Began) {
                Phase::Began
            } else if p.contains(NSEventPhase::Changed) {
                Phase::Changed
            } else if p.contains(NSEventPhase::Ended) || p.contains(NSEventPhase::Cancelled) {
                Phase::Ended
            } else {
                Phase::Other
            };
            Some(LessonInput::Scroll {
                dx: event.scrollingDeltaX(),
                dy: event.scrollingDeltaY(),
                phase,
                precise: event.hasPreciseScrollingDeltas(),
            })
        }
        NSEventType::KeyDown => {
            let m = event.modifierFlags();
            Some(LessonInput::Key {
                code: event.keyCode(),
                cmd: m.contains(NSEventModifierFlags::Command),
                opt: m.contains(NSEventModifierFlags::Option),
                ctrl: m.contains(NSEventModifierFlags::Control),
                shift: m.contains(NSEventModifierFlags::Shift),
            })
        }
        _ => None,
    }
}

/// Whether the app should swallow the event: only a key that completed a lesson.
pub fn swallow(input: &LessonInput, matched: bool) -> bool {
    matched && matches!(input, LessonInput::Key { .. })
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::shortcuts::SpaceModifier;
    use onyx_onboarding::lessons::LessonDetector;

    #[test]
    fn swallowed_cmd_t_does_not_reach_the_bar() {
        let mut d = LessonDetector::new(SpaceModifier::Option);
        let cmd_t = LessonInput::Key {
            code: 17,
            cmd: true,
            opt: false,
            ctrl: false,
            shift: false,
        };
        assert!(swallow(&cmd_t, d.feed(cmd_t).is_some()));
        let plain_t = LessonInput::Key {
            code: 17,
            cmd: false,
            opt: false,
            ctrl: false,
            shift: false,
        };
        assert!(!swallow(&plain_t, d.feed(plain_t).is_some()));
        // A finished swipe completes the lesson but the scroll still reaches the page.
        let end = LessonInput::Scroll {
            dx: 0.0,
            dy: 0.0,
            phase: Phase::Ended,
            precise: true,
        };
        assert!(!swallow(&end, true));
    }
}
