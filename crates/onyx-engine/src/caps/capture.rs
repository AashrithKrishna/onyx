//! Screenshots and PDF. Printing needs a window, so it is a concrete method of the engine's
//! page type rather than part of this trait.

pub trait PageCapture {
    /// A PNG of the visible page, `width` points wide (its own width when `None`).
    fn snapshot_visible(&self, width: Option<f64>, done: Box<dyn FnOnce(Option<Vec<u8>>)>);
    /// The page as a PDF.
    fn pdf(&self, done: Box<dyn FnOnce(Option<Vec<u8>>)>);
    /// The whole page as a PNG, at most `max_height` pixels tall (longer pages are cut).
    fn full_page_png(&self, max_height: u32, done: Box<dyn FnOnce(Option<Vec<u8>>)>);
}
