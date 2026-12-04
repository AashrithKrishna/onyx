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
}

impl LibraryTab {
    pub const ALL: [LibraryTab; 7] = [
        LibraryTab::History,
        LibraryTab::Archive,
        LibraryTab::Spaces,
        LibraryTab::Downloads,
        LibraryTab::Media,
        LibraryTab::Boosts,
        LibraryTab::SiteRules,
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
}
