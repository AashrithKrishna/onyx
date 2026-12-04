//! Picture-in-picture for the largest visible video of a page.

/// A rectangle in the page's own coordinates (points, top-left origin).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub trait PagePip {
    /// Turns picture-in-picture on (`Some(true)`), off (`Some(false)`) or flips it (`None`)
    /// for the largest visible video. `screened` first applies the automatic-PiP refusal (a
    /// video that opted out is left alone). `done` gets whether a video is now in PiP.
    fn set_pip(&self, on: Option<bool>, screened: bool, done: Box<dyn FnOnce(bool)>);
    /// Whether a video of the page is in picture-in-picture now.
    fn is_pip(&self, done: Box<dyn FnOnce(bool)>);
    /// The largest visible video's rectangle, or `None` when there is none.
    fn video_rect(&self, done: Box<dyn FnOnce(Option<Rect>)>);
}
