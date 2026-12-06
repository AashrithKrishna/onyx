//! The Library overlay's pure parts: its sections, width and swipe decision, ported from Nook's
//! `LibrarySwipeDecision.swift` and `NookDesign` values.

use serde::{Deserialize, Serialize};

/// Faster than this (points a second) at lift, the direction alone decides.
pub const FLICK: f64 = 150.0;
/// A slow drag commits this far past where it started.
pub const COMMIT: f64 = 40.0;
pub const MIN_WIDTH: f64 = 417.0;
pub const EDGE_GAP: f64 = 56.0;
/// How much of a pull past fully open still moves the panel.
pub const RUBBER_BAND: f64 = 0.55;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LibraryTab {
    History,
    Archive,
    Spaces,
    Downloads,
    Media,
    Boosts,
    SiteRules,
    Bookmarks,
}

impl LibraryTab {
    pub const ALL: [LibraryTab; 8] = [
        LibraryTab::History,
        LibraryTab::Archive,
        LibraryTab::Spaces,
        LibraryTab::Downloads,
        LibraryTab::Media,
        LibraryTab::Boosts,
        LibraryTab::SiteRules,
        LibraryTab::Bookmarks,
    ];

    pub fn preferred_width(&self) -> f64 {
        match self {
            LibraryTab::Spaces => 840.0,
            _ => 420.0,
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            LibraryTab::History => "History",
            LibraryTab::Archive => "Archive",
            LibraryTab::Spaces => "Spaces",
            LibraryTab::Downloads => "Downloads",
            LibraryTab::Media => "Media",
            LibraryTab::Boosts => "Boosts",
            LibraryTab::SiteRules => "Site rules",
            LibraryTab::Bookmarks => "Bookmarks",
        }
    }

    /// History, Archive and Spaces never show in a private window.
    pub fn shown_in_private(&self) -> bool {
        matches!(
            self,
            LibraryTab::Downloads | LibraryTab::Boosts | LibraryTab::SiteRules
        )
    }
}

/// `max(417, min(preferred, window_width - 56))`, Arc's rule.
pub fn width(preferred: f64, window_width: f64) -> f64 {
    MIN_WIDTH.max(preferred.min(window_width - EDGE_GAP))
}

/// Whether a released swipe ends open. `distance` is how far out it is (0 shut, `width` open);
/// `velocity` is positive toward open; `was_open` is where the swipe started.
pub fn opens(distance: f64, velocity: f64, width: f64, was_open: bool) -> bool {
    if velocity.abs() > FLICK {
        return velocity > 0.0;
    }
    if was_open {
        distance > width - COMMIT
    } else {
        distance > COMMIT
    }
}

/// How far out the panel shows: the drag under the fingers, rubber-banded past fully open, or
/// the resting state when no drag is running.
pub fn shown(drag: Option<f64>, open: bool, width: f64) -> f64 {
    match drag {
        None if open => width,
        None => 0.0,
        Some(d) if d > width => width + (d - width) * RUBBER_BAND,
        Some(d) => d.max(0.0),
    }
}

/// How far the browser moves aside: the sidebar slides out of view as the Library comes in.
pub fn push(shown: f64, width: f64, sidebar_width: f64) -> f64 {
    let progress = if width > 0.0 {
        (shown / width).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (shown - sidebar_width * progress).max(0.0)
}

/// What the app does with one scroll event of a swipe over the open Library.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CloseCommand {
    /// Not ours: AppKit (the list under the pointer) has it.
    Pass,
    /// The axis is not known yet: keep the event back, and swallow it.
    Hold,
    /// The held events were a vertical scroll after all: give them to AppKit in order, then
    /// this one.
    Replay,
    /// Ours, nothing to draw.
    Swallow,
    /// Show the Library `distance` points out (0 shut, `width` open), under the fingers.
    Drag { distance: f64 },
    /// The fingers lifted: settle by [`opens`], `velocity` positive toward open.
    Release { distance: f64, velocity: f64 },
}

#[derive(Clone, Debug, PartialEq)]
enum CloseState {
    Idle,
    /// A vertical gesture: the lists have it.
    Passing,
    /// Too little movement to tell the axis: what it added up to.
    Undecided {
        dx: f64,
        dy: f64,
    },
    Dragging,
    /// A sideways gesture ended: its momentum is ours.
    Momentum,
}

/// A sideways swipe over the open Library pulls it shut under the fingers. The axis is decided
/// like the space pager's (a first event with no movement waits, and nothing reaches AppKit
/// until it is known); the release is Nook's [`opens`], the same rule that opens it.
#[derive(Clone, Debug)]
pub struct CloseGesture {
    state: CloseState,
    width: f64,
    natural: bool,
    /// How far the fingers have moved toward open (negative: shut).
    travel: f64,
    samples: Vec<(f64, f64)>,
    replay: bool,
}

impl CloseGesture {
    pub fn new() -> Self {
        Self {
            state: CloseState::Idle,
            width: 0.0,
            natural: false,
            travel: 0.0,
            samples: Vec::new(),
            replay: false,
        }
    }

    /// The Library's width and the swipe direction setting, read before each event.
    pub fn configure(&mut self, width: f64, natural: bool) {
        if matches!(self.state, CloseState::Idle | CloseState::Momentum) {
            self.width = width;
            self.natural = natural;
        }
    }

    /// Whether a gesture of this one's is running (its events, momentum included, are ours).
    pub fn is_active(&self) -> bool {
        self.state != CloseState::Idle
    }

    pub fn is_holding(&self) -> bool {
        matches!(self.state, CloseState::Undecided { .. })
    }

    /// Whether the held events are to be replayed (once per answer).
    pub fn take_replay(&mut self) -> bool {
        std::mem::take(&mut self.replay)
    }

    fn distance(&self) -> f64 {
        (self.width + self.travel).max(0.0)
    }

    pub fn handle(&mut self, input: &crate::pager::ScrollInput) -> CloseCommand {
        use crate::pager::Phase;
        self.replay = false;
        if !input.precise || self.width <= 0.0 {
            return CloseCommand::Pass;
        }
        if input.momentum != Phase::None {
            let ours = self.state == CloseState::Momentum;
            if matches!(input.momentum, Phase::Ended | Phase::Cancelled) && ours {
                self.state = CloseState::Idle;
            }
            return if ours {
                CloseCommand::Swallow
            } else {
                CloseCommand::Pass
            };
        }
        // Toward open is positive.
        let dx = if self.natural { -input.dx } else { input.dx };
        match input.phase {
            Phase::Began => {
                self.state = CloseState::Idle;
                let command = self.lock(dx, input.dy, 0.0, 0.0, input.time);
                self.replay = false;
                command
            }
            Phase::Changed => match self.state {
                CloseState::Dragging => self.moved(dx, input.time),
                CloseState::Passing => CloseCommand::Pass,
                CloseState::Undecided { dx: ax, dy: ay } => {
                    self.lock(dx, input.dy, ax, ay, input.time)
                }
                CloseState::Idle | CloseState::Momentum => {
                    self.lock(dx, input.dy, 0.0, 0.0, input.time)
                }
            },
            Phase::Ended | Phase::Cancelled => match self.state {
                CloseState::Dragging => {
                    let distance = self.distance();
                    let velocity = if input.phase == Phase::Ended {
                        crate::pager::velocity(&self.samples)
                    } else {
                        0.0
                    };
                    self.state = CloseState::Momentum;
                    CloseCommand::Release { distance, velocity }
                }
                _ => {
                    self.replay = matches!(self.state, CloseState::Undecided { .. });
                    self.state = CloseState::Idle;
                    CloseCommand::Pass
                }
            },
            _ if self.state == CloseState::Dragging => CloseCommand::Swallow,
            _ => CloseCommand::Pass,
        }
    }

    /// Decides the axis from what the gesture has moved so far (`ax`, `ay`) and this event.
    fn lock(&mut self, dx: f64, dy: f64, ax: f64, ay: f64, time: f64) -> CloseCommand {
        let (tx, ty) = (ax + dx, ay + dy);
        if tx.abs() + ty.abs() < crate::pager::LOCK_DISTANCE {
            self.state = CloseState::Undecided { dx: tx, dy: ty };
            return CloseCommand::Hold;
        }
        if tx.abs() <= ty.abs() {
            self.replay = matches!(self.state, CloseState::Undecided { .. });
            self.state = CloseState::Passing;
            return CloseCommand::Pass;
        }
        self.state = CloseState::Dragging;
        self.travel = 0.0;
        self.samples.clear();
        // Everything the swipe has moved since it began counts, not just this event.
        self.moved(tx, time)
    }

    fn moved(&mut self, dx: f64, time: f64) -> CloseCommand {
        self.travel += dx;
        self.samples
            .retain(|s| time - s.0 <= crate::pager::VELOCITY_WINDOW);
        self.samples.push((time, self.travel));
        CloseCommand::Drag {
            distance: self.distance(),
        }
    }
}

impl Default for CloseGesture {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f64 = 840.0;

    #[test]
    fn width_respects_min_and_edge_gap() {
        assert_eq!(width(840.0, 1600.0), 840.0);
        assert_eq!(width(840.0, 800.0), 744.0);
        assert_eq!(width(420.0, 800.0), 420.0);
        assert_eq!(width(420.0, 440.0), 417.0);
        assert_eq!(width(840.0, 300.0), 417.0);
    }

    #[test]
    fn fast_flick_decides_by_direction() {
        assert!(opens(25.0, 600.0, W, false));
        assert!(!opens(500.0, -400.0, W, false));
        assert!(!opens(W - 20.0, -600.0, W, true));
    }

    #[test]
    fn slow_drag_commits_past_40() {
        assert!(opens(60.0, 0.0, W, false));
        assert!(!opens(20.0, 0.0, W, false));
    }

    #[test]
    fn slow_drag_from_open_needs_width_minus_40() {
        assert!(!opens(W - 60.0, 0.0, W, true));
        assert!(opens(W - 20.0, 0.0, W, true));
    }

    #[test]
    fn shown_rubber_bands_past_open() {
        assert_eq!(shown(None, true, W), W);
        assert_eq!(shown(None, false, W), 0.0);
        assert_eq!(shown(Some(-10.0), false, W), 0.0);
        assert_eq!(shown(Some(100.0), false, W), 100.0);
        assert_eq!(shown(Some(W + 100.0), true, W), W + 55.0);
    }

    #[test]
    fn push_is_zero_when_closed_and_width_minus_sidebar_when_open() {
        assert_eq!(push(0.0, W, 260.0), 0.0);
        assert_eq!(push(W, W, 260.0), W - 260.0);
        assert_eq!(push(W / 2.0, W, 260.0), W / 2.0 - 130.0);
    }

    #[test]
    fn media_sits_after_downloads_and_is_hidden_in_private_windows() {
        let i = LibraryTab::ALL
            .iter()
            .position(|t| *t == LibraryTab::Media)
            .unwrap();
        assert_eq!(LibraryTab::ALL[i - 1], LibraryTab::Downloads);
        assert!(!LibraryTab::Media.shown_in_private());
        assert_eq!(LibraryTab::Media.title(), "Media");
        assert_eq!(
            serde_json::to_string(&LibraryTab::Media).unwrap(),
            "\"media\""
        );
    }

    #[test]
    fn private_windows_hide_history_archive_and_spaces() {
        let shown: Vec<_> = LibraryTab::ALL
            .iter()
            .filter(|t| t.shown_in_private())
            .collect();
        assert_eq!(
            shown,
            [
                &LibraryTab::Downloads,
                &LibraryTab::Boosts,
                &LibraryTab::SiteRules
            ]
        );
        assert_eq!(
            serde_json::to_string(&LibraryTab::SiteRules).unwrap(),
            "\"site-rules\""
        );
    }

    // MARK: Closing by swipe

    use crate::pager::{Phase, ScrollInput};

    fn ev(phase: Phase, dx: f64, dy: f64, time: f64) -> ScrollInput {
        ScrollInput {
            phase,
            momentum: Phase::None,
            dx,
            dy,
            precise: true,
            time,
        }
    }

    fn open_gesture() -> CloseGesture {
        let mut g = CloseGesture::new();
        g.configure(W, false);
        g
    }

    #[test]
    fn swiping_shut_tracks_the_fingers_one_to_one() {
        let mut g = open_gesture();
        assert_eq!(
            g.handle(&ev(Phase::Began, 0.0, 0.0, 0.0)),
            CloseCommand::Hold
        );
        assert_eq!(
            g.handle(&ev(Phase::Changed, -30.0, 0.5, 0.01)),
            CloseCommand::Drag { distance: W - 30.0 }
        );
        assert_eq!(
            g.handle(&ev(Phase::Changed, -50.0, 0.0, 0.02)),
            CloseCommand::Drag { distance: W - 80.0 }
        );
        // Fingers back: it follows them back (a cancelled swipe stays open).
        assert_eq!(
            g.handle(&ev(Phase::Changed, 70.0, 0.0, 0.5)),
            CloseCommand::Drag { distance: W - 10.0 }
        );
        assert!(!g.take_replay());
    }

    #[test]
    fn release_uses_nooks_rule() {
        // Slow and past the commit distance: shut. Slow and short of it: back open.
        for (moved, shut) in [(-200.0, true), (-20.0, false)] {
            let mut g = open_gesture();
            g.handle(&ev(Phase::Began, 0.0, 0.0, 0.0));
            g.handle(&ev(Phase::Changed, moved, 0.0, 1.0));
            let CloseCommand::Release { distance, velocity } =
                g.handle(&ev(Phase::Ended, 0.0, 0.0, 2.0))
            else {
                panic!("expected a release")
            };
            assert!(velocity.abs() <= FLICK);
            assert_eq!(opens(distance, velocity, W, true), !shut);
        }
        // A quick flick shut wins even a short way in.
        let mut g = open_gesture();
        g.handle(&ev(Phase::Began, 0.0, 0.0, 0.0));
        g.handle(&ev(Phase::Changed, -10.0, 0.0, 1.00));
        g.handle(&ev(Phase::Changed, -10.0, 0.0, 1.02));
        let CloseCommand::Release { distance, velocity } =
            g.handle(&ev(Phase::Ended, 0.0, 0.0, 1.03))
        else {
            panic!("expected a release")
        };
        assert!(velocity < -FLICK, "{velocity}");
        assert!(!opens(distance, velocity, W, true));
    }

    #[test]
    fn vertical_scroll_is_held_then_replayed_to_the_list() {
        let mut g = open_gesture();
        assert_eq!(
            g.handle(&ev(Phase::Began, 0.0, 0.0, 0.0)),
            CloseCommand::Hold
        );
        assert_eq!(
            g.handle(&ev(Phase::Changed, 0.5, 2.0, 0.01)),
            CloseCommand::Hold
        );
        assert_eq!(
            g.handle(&ev(Phase::Changed, 0.5, 9.0, 0.02)),
            CloseCommand::Pass
        );
        assert!(g.take_replay());
        // The rest passes, even if it drifts sideways.
        assert_eq!(
            g.handle(&ev(Phase::Changed, -60.0, 1.0, 0.03)),
            CloseCommand::Pass
        );
        assert!(!g.take_replay());
        assert_eq!(
            g.handle(&ev(Phase::Ended, 0.0, 0.0, 0.04)),
            CloseCommand::Pass
        );
        assert!(!g.is_active());
    }

    #[test]
    fn a_tap_is_replayed_and_a_sideways_swipe_replays_nothing() {
        let mut g = open_gesture();
        g.handle(&ev(Phase::Began, 0.0, 0.0, 0.0));
        assert_eq!(
            g.handle(&ev(Phase::Ended, 0.0, 0.0, 0.01)),
            CloseCommand::Pass
        );
        assert!(g.take_replay());
        let mut g = open_gesture();
        g.handle(&ev(Phase::Began, -1.0, 0.0, 0.0));
        assert!(matches!(
            g.handle(&ev(Phase::Changed, -8.0, 0.0, 0.01)),
            CloseCommand::Drag { .. }
        ));
        assert!(!g.take_replay());
    }

    #[test]
    fn momentum_after_a_swipe_is_swallowed_and_a_mouse_wheel_passes() {
        let mut g = open_gesture();
        g.handle(&ev(Phase::Began, -30.0, 0.0, 0.0));
        g.handle(&ev(Phase::Ended, 0.0, 0.0, 0.01));
        let mut m = ev(Phase::None, -5.0, 0.0, 0.02);
        m.momentum = Phase::Changed;
        assert_eq!(g.handle(&m), CloseCommand::Swallow);
        m.momentum = Phase::Ended;
        assert_eq!(g.handle(&m), CloseCommand::Swallow);
        assert!(!g.is_active());
        let mut wheel = ev(Phase::None, -5.0, 0.0, 0.03);
        wheel.precise = false;
        assert_eq!(g.handle(&wheel), CloseCommand::Pass);
    }

    #[test]
    fn reversed_direction_setting_flips_the_swipe() {
        let mut g = CloseGesture::new();
        g.configure(W, true);
        g.handle(&ev(Phase::Began, 0.0, 0.0, 0.0));
        assert_eq!(
            g.handle(&ev(Phase::Changed, 30.0, 0.0, 0.01)),
            CloseCommand::Drag { distance: W - 30.0 }
        );
    }
}
