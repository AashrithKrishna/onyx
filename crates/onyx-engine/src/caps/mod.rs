//! Capabilities a page can offer beyond loading. Each is a small trait an engine implements;
//! the app depends on these, never on an engine.

pub mod download_progress;
pub mod media;
pub mod pip;

pub use download_progress::DownloadObserver;
pub use media::PageMedia;
pub use pip::{PagePip, Rect};
