//! Hearing how downloads go, for the downloads list.

use std::path::PathBuf;

use url::Url;
use uuid::Uuid;

/// Told about every download the host agreed to save. Calls come on the main thread, in order:
/// `started`, `progress` (coalesced, at most ten a second) and `finished`.
pub trait DownloadObserver {
    /// `name` is the file name chosen; `private` is true for a private window's download.
    fn started(&self, id: Uuid, url: &Url, name: &str, private: bool);
    fn progress(&self, id: Uuid, received: u64, total: Option<u64>);
    /// The saved path, or why it failed.
    fn finished(&self, id: Uuid, result: Result<PathBuf, String>);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::{PageMedia, PagePip, Rect};

    struct Stub;
    impl PagePip for Stub {
        fn set_pip(&self, _: Option<bool>, _: bool, done: Box<dyn FnOnce(bool)>) {
            done(false)
        }
        fn is_pip(&self, done: Box<dyn FnOnce(bool)>) {
            done(false)
        }
        fn video_rect(&self, done: Box<dyn FnOnce(Option<Rect>)>) {
            done(None)
        }
    }
    impl PageMedia for Stub {
        fn run_media_script(&self, _: &str, done: Box<dyn FnOnce(Option<String>)>) {
            done(None)
        }
    }
    struct Obs;
    impl DownloadObserver for Obs {
        fn started(&self, _: Uuid, _: &Url, _: &str, _: bool) {}
        fn progress(&self, _: Uuid, _: u64, _: Option<u64>) {}
        fn finished(&self, _: Uuid, _: Result<PathBuf, String>) {}
    }

    #[test]
    fn caps_compile_without_objc() {
        let flag: &'static std::cell::Cell<bool> = Box::leak(Box::new(std::cell::Cell::new(true)));
        Stub.set_pip(None, false, Box::new(move |v| flag.set(v)));
        assert!(!flag.get());
        Stub.is_pip(Box::new(|_| {}));
        Stub.video_rect(Box::new(|r| assert!(r.is_none())));
        Stub.run_media_script("1", Box::new(|r| assert!(r.is_none())));
        Obs.started(
            Uuid::nil(),
            &Url::parse("https://a.test/").unwrap(),
            "a",
            false,
        );
        Obs.progress(Uuid::nil(), 1, None);
        Obs.finished(Uuid::nil(), Err("x".into()));
    }
}
