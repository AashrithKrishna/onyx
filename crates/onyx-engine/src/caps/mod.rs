//! Optional page abilities as small neutral traits, so `PageView` stays small and an engine
//! that lacks one simply does not implement it.

pub mod auth;
pub mod capture;
pub mod download_progress;
pub mod find;
pub mod history;
pub mod media;
pub mod pip;
pub mod zoom;

pub use auth::{AuthAnswer, AuthChallenge, AuthHost};
pub use capture::PageCapture;
pub use download_progress::DownloadObserver;
pub use find::{FindOutcome, PageFind};
pub use history::{BackForwardEntry, PageHistory};
pub use media::PageMedia;
pub use pip::{PagePip, Rect};
pub use zoom::PageZoom;

#[cfg(test)]
mod tests {
    use super::*;

    struct Stub;
    impl PageFind for Stub {
        fn find(&self, _: &str, _: bool, _: bool, done: Box<dyn FnOnce(FindOutcome)>) {
            done(FindOutcome { matched: false })
        }
        fn clear_find(&self) {}
        fn count_matches(&self, _: &str, _: usize, done: Box<dyn FnOnce(usize)>) {
            done(0)
        }
    }
    impl PageZoom for Stub {
        fn zoom(&self) -> f64 {
            1.0
        }
        fn set_zoom(&self, _: f64) {}
    }
    impl PageHistory for Stub {
        fn back_list(&self) -> Vec<BackForwardEntry> {
            Vec::new()
        }
        fn forward_list(&self) -> Vec<BackForwardEntry> {
            Vec::new()
        }
        fn go_to(&self, _: i32) -> bool {
            false
        }
    }
    impl PageCapture for Stub {
        fn snapshot_visible(&self, _: Option<f64>, done: Box<dyn FnOnce(Option<Vec<u8>>)>) {
            done(None)
        }
        fn pdf(&self, done: Box<dyn FnOnce(Option<Vec<u8>>)>) {
            done(None)
        }
        fn full_page_png(&self, _: u32, done: Box<dyn FnOnce(Option<Vec<u8>>)>) {
            done(None)
        }
    }

    #[test]
    fn caps_have_no_objc_types() {
        // Compiles with no platform crate: the traits are implementable by any engine.
        let s = Stub;
        assert_eq!(s.zoom(), 1.0);
        assert!(s.back_list().is_empty() && !s.go_to(1));
    }
}
