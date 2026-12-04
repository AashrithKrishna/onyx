//! Recognises the tour's two native lessons from raw input: switching space (a two-finger
//! sideways swipe or the space shortcut) and opening the bar (Cmd-T).

use onyx_core::shortcuts::{Mods, SpaceModifier, space_index};

use crate::msg::Lesson;

/// Total sideways travel, in points, that counts as a space swipe.
pub const SWIPE_DISTANCE: f64 = 120.0;
/// Key code of T.
const KEY_T: u16 = 17;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Began,
    Changed,
    Ended,
    /// Momentum or a mouse wheel: ignored.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LessonInput {
    Scroll {
        dx: f64,
        dy: f64,
        phase: Phase,
        precise: bool,
    },
    Key {
        code: u16,
        cmd: bool,
        opt: bool,
        ctrl: bool,
        shift: bool,
    },
}

pub struct LessonDetector {
    want: SpaceModifier,
    dx: f64,
    dy: f64,
    tracking: bool,
}

impl LessonDetector {
    pub fn new(want: SpaceModifier) -> Self {
        LessonDetector {
            want,
            dx: 0.0,
            dy: 0.0,
            tracking: false,
        }
    }

    pub fn feed(&mut self, input: LessonInput) -> Option<Lesson> {
        match input {
            LessonInput::Scroll {
                dx,
                dy,
                phase,
                precise,
            } => {
                if !precise {
                    return None;
                }
                match phase {
                    Phase::Began => {
                        (self.dx, self.dy, self.tracking) = (dx, dy, true);
                        None
                    }
                    Phase::Changed if self.tracking => {
                        self.dx += dx;
                        self.dy += dy;
                        None
                    }
                    Phase::Ended if self.tracking => {
                        self.tracking = false;
                        let (x, y) = (self.dx + dx, self.dy + dy);
                        (x.abs() >= SWIPE_DISTANCE && x.abs() > y.abs()).then_some(Lesson::Spaces)
                    }
                    _ => None,
                }
            }
            LessonInput::Key {
                code,
                cmd,
                opt,
                ctrl,
                shift,
            } => {
                let mods = Mods {
                    cmd,
                    opt,
                    ctrl,
                    shift,
                };
                if space_index(code, mods, self.want, 9).is_some() {
                    Some(Lesson::Spaces)
                } else if code == KEY_T && cmd && !opt && !ctrl && !shift {
                    Some(Lesson::Search)
                } else {
                    None
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scroll(dx: f64, dy: f64, phase: Phase) -> LessonInput {
        LessonInput::Scroll {
            dx,
            dy,
            phase,
            precise: true,
        }
    }

    fn key(code: u16, cmd: bool, opt: bool, ctrl: bool, shift: bool) -> LessonInput {
        LessonInput::Key {
            code,
            cmd,
            opt,
            ctrl,
            shift,
        }
    }

    fn swipe(d: &mut LessonDetector, steps: &[(f64, f64)]) -> Option<Lesson> {
        d.feed(scroll(0.0, 0.0, Phase::Began));
        for (x, y) in steps {
            assert_eq!(d.feed(scroll(*x, *y, Phase::Changed)), None);
        }
        d.feed(scroll(0.0, 0.0, Phase::Ended))
    }

    #[test]
    fn horizontal_two_finger_swipe_completes_spaces() {
        let mut d = LessonDetector::new(SpaceModifier::Option);
        assert_eq!(swipe(&mut d, &[(-50.0, 3.0); 3]), Some(Lesson::Spaces));
    }

    #[test]
    fn vertical_scroll_does_not() {
        let mut d = LessonDetector::new(SpaceModifier::Option);
        assert_eq!(swipe(&mut d, &[(40.0, 90.0); 4]), None);
    }

    #[test]
    fn short_swipe_does_not() {
        let mut d = LessonDetector::new(SpaceModifier::Option);
        assert_eq!(swipe(&mut d, &[(30.0, 0.0); 3]), None);
        // A mouse wheel never counts.
        let mut d = LessonDetector::new(SpaceModifier::Option);
        for _ in 0..10 {
            let wheel = LessonInput::Scroll {
                dx: 80.0,
                dy: 0.0,
                phase: Phase::Other,
                precise: false,
            };
            assert_eq!(d.feed(wheel), None);
        }
    }

    #[test]
    fn option_digit_completes_spaces_for_option_mode() {
        let mut d = LessonDetector::new(SpaceModifier::Option);
        assert_eq!(
            d.feed(key(19, false, true, false, false)),
            Some(Lesson::Spaces)
        );
        assert_eq!(d.feed(key(19, false, false, true, false)), None);
    }

    #[test]
    fn control_digit_completes_spaces_for_control_mode() {
        let mut d = LessonDetector::new(SpaceModifier::Control);
        assert_eq!(
            d.feed(key(18, false, false, true, false)),
            Some(Lesson::Spaces)
        );
        assert_eq!(d.feed(key(18, false, true, false, false)), None);
    }

    #[test]
    fn cmd_t_completes_search() {
        let mut d = LessonDetector::new(SpaceModifier::Option);
        assert_eq!(
            d.feed(key(17, true, false, false, false)),
            Some(Lesson::Search)
        );
    }

    #[test]
    fn cmd_shift_t_does_not() {
        let mut d = LessonDetector::new(SpaceModifier::Option);
        assert_eq!(d.feed(key(17, true, false, false, true)), None);
        assert_eq!(d.feed(key(17, false, false, false, false)), None);
    }
}
