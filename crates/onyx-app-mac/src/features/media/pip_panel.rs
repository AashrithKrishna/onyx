//! The docked picture-in-picture panel's geometry and ownership rules.
//!
//! Docking is not built in this version: whether a live `WKWebView` can be moved into a cropped
//! panel and back reliably could not be checked without driving the screen (see
//! `docs/spikes.md`, "Docked PiP"). What is here is the part that does not depend on that
//! answer: where the panel and its crop go, what a pop-out remembers, and a parent tracker
//! that proves a web view is never left without a parent. "Dock in sidebar" stays hidden.

#![allow(dead_code, reason = "docking is not built: only the model is, and it is tested")]

use onyx_engine::caps::Rect;

/// The panel's size for a sidebar `width` wide: the video's own shape, 16:9 when it is unknown
/// or degenerate.
pub fn docked_size(video: Option<Rect>, width: f64) -> (f64, f64) {
    let ratio = video
        .filter(|r| r.width > 0.0 && r.height > 0.0 && r.width.is_finite() && r.height.is_finite())
        .map_or(16.0 / 9.0, |r| r.width / r.height);
    // A very tall or very wide video would swallow the sidebar or vanish.
    let ratio = ratio.clamp(0.5, 3.0);
    (width, (width / ratio).round())
}

/// The crop, in the web view's own coordinates, that shows only the video: `video` itself, or
/// the whole view when there is no rectangle.
pub fn crop(video: Option<Rect>, view: (f64, f64)) -> Rect {
    video.unwrap_or(Rect {
        x: 0.0,
        y: 0.0,
        width: view.0,
        height: view.1,
    })
}

/// A floating frame, remembered between pop-outs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Default)]
pub struct PopOutFrame(Option<Frame>);

impl PopOutFrame {
    pub fn remember(&mut self, f: Frame) {
        if f.width > 0.0 && f.height > 0.0 {
            self.0 = Some(f);
        }
    }

    /// Where the next pop-out goes: the remembered frame, or `fallback`.
    pub fn next(&self, fallback: Frame) -> Frame {
        self.0.unwrap_or(fallback)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parent {
    Page,
    Panel,
    Floating,
}

/// Where a web view lives. Every move goes through here and leaves exactly one parent.
#[derive(Debug)]
pub struct Parents {
    now: Parent,
    /// How many times the view was attached somewhere: each move is one.
    attaches: usize,
}

impl Default for Parents {
    fn default() -> Self {
        Parents {
            now: Parent::Page,
            attaches: 0,
        }
    }
}

impl Parents {
    pub fn parent(&self) -> Parent {
        self.now
    }

    pub fn attaches(&self) -> usize {
        self.attaches
    }

    /// Moves the view to `to` (removing it from where it was first). No move if it is there.
    pub fn move_to(&mut self, to: Parent) -> bool {
        if self.now == to {
            return false;
        }
        self.now = to;
        self.attaches += 1;
        true
    }

    /// "Return to tab": back to the page, once however many times it is asked.
    pub fn return_to_tab(&mut self) -> bool {
        self.move_to(Parent::Page)
    }

    /// The tab is closing: the panel goes first, so no view is left without a parent. Returns
    /// whether a panel had to be torn down.
    pub fn tab_closed(&mut self) -> bool {
        let had_panel = self.now != Parent::Page;
        self.now = Parent::Page;
        had_panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(w: f64, h: f64) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width: w,
            height: h,
        }
    }

    #[test]
    fn docked_panel_frame_follows_video_rect_with_16_9_fallback() {
        assert_eq!(docked_size(Some(r(400.0, 300.0)), 240.0), (240.0, 180.0));
        assert_eq!(docked_size(None, 320.0), (320.0, 180.0));
        assert_eq!(docked_size(Some(r(0.0, 0.0)), 320.0), (320.0, 180.0));
        assert_eq!(docked_size(Some(r(f64::NAN, 10.0)), 320.0), (320.0, 180.0));
        // Extreme shapes are held to a sane range.
        assert_eq!(docked_size(Some(r(2000.0, 10.0)), 300.0).1, 100.0);
        assert_eq!(docked_size(Some(r(10.0, 2000.0)), 300.0).1, 600.0);
        assert_eq!(crop(Some(r(10.0, 5.0)), (800.0, 600.0)), r(10.0, 5.0));
        assert_eq!(crop(None, (800.0, 600.0)), r(800.0, 600.0));
    }

    #[test]
    fn pop_out_remembers_frame() {
        let fallback = Frame { x: 10.0, y: 10.0, width: 320.0, height: 180.0 };
        let mut p = PopOutFrame::default();
        assert_eq!(p.next(fallback), fallback);
        let moved = Frame { x: 500.0, y: 40.0, width: 400.0, height: 225.0 };
        p.remember(moved);
        assert_eq!(p.next(fallback), moved);
        p.remember(Frame { x: 0.0, y: 0.0, width: 0.0, height: 0.0 });
        assert_eq!(p.next(fallback), moved, "an empty frame is not remembered");
    }

    #[test]
    fn return_to_tab_reparents_web_view_exactly_once() {
        let mut p = Parents::default();
        assert!(p.move_to(Parent::Panel));
        assert_eq!(p.parent(), Parent::Panel);
        assert!(p.return_to_tab());
        assert!(!p.return_to_tab(), "already home");
        assert_eq!(p.parent(), Parent::Page);
        // One move out, one move back: two attaches, never a moment without a parent.
        assert_eq!(p.attaches(), 2);
    }

    #[test]
    fn tab_close_while_docked_tears_down_panel_first() {
        let mut p = Parents::default();
        p.move_to(Parent::Floating);
        assert!(p.tab_closed());
        assert_eq!(p.parent(), Parent::Page);
        assert!(!p.tab_closed());
    }
}
