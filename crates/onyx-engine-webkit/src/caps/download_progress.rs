//! Tells the app's `DownloadObserver` how each download goes, by watching `WKDownload.progress`
//! (KVO on its fraction), coalesced to ten updates a second.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{
    NSKeyValueObservingOptions, NSObjectNSKeyValueObserverRegistration, NSProgress,
    NSProgressReporting, NSString,
};
use objc2_web_kit::WKDownload;
use onyx_engine::caps::DownloadObserver;
use url::Url;
use uuid::Uuid;

/// The least time between two progress calls for one download.
pub const COALESCE: Duration = Duration::from_millis(100);
const KEY: &str = "fractionCompleted";

type Custom = (Rc<dyn DownloadObserver>, Rc<dyn Fn()>);

thread_local! {
    /// Downloads being watched, so one can be cancelled by its id.
    static LIVE: RefCell<std::collections::HashMap<Uuid, (Retained<WKDownload>, Tracker)>> =
        RefCell::default();
    /// Downloads the app runs itself (no WKDownload): their cancel callbacks, by id.
    static CUSTOM: RefCell<std::collections::HashMap<Uuid, Custom>> =
        RefCell::default();
    static OBSERVER: RefCell<Option<Rc<dyn DownloadObserver>>> = const { RefCell::new(None) };
}

/// Cancels the download `id` (from `DownloadObserver::started`). Its observer then hears
/// `finished` with an error; the app, which asked for the cancel, treats that as cancelled.
pub fn cancel_download(id: Uuid) {
    // Take the callback out first: it must not run under a borrow.
    let custom = CUSTOM.with(|c| c.borrow().get(&id).map(|(_, cancel)| cancel.clone()));
    if let Some(cancel) = custom {
        cancel();
        end_custom(id, Err("Cancelled".into()));
        return;
    }
    let d = LIVE.with(|l| l.borrow().get(&id).map(|(d, _)| d.clone()));
    if let Some(d) = d {
        // SAFETY: cancelling a live download on the main thread; no resume data is wanted.
        unsafe { d.cancel(None) };
        // WebKit may not call the delegate for a cancel, so end it here.
        end(id, Err("Cancelled".into()));
    }
}

/// Registers the app's observer. It hears of every download started afterwards, from every
/// page. Without one nothing changes.
pub fn set_download_observer(o: Rc<dyn DownloadObserver>) {
    OBSERVER.with(|c| *c.borrow_mut() = Some(o));
}

fn observer() -> Option<Rc<dyn DownloadObserver>> {
    OBSERVER.with(|c| c.borrow().clone())
}

/// Whether a progress call may go out now, given the last one.
pub(crate) fn due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|l| now.duration_since(l) >= COALESCE)
}

struct WatchIvars {
    id: Uuid,
    observer: Rc<dyn DownloadObserver>,
    last: Cell<Option<Instant>>,
    /// The size the response promised, if it did.
    expected: Option<u64>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDownloadProgressWatcher"]
    #[ivars = WatchIvars]
    struct Watcher;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Watcher {}

    impl Watcher {
        // SAFETY: matches -[NSObject observeValueForKeyPath:ofObject:change:context:].
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key: Option<&NSString>,
            object: Option<&AnyObject>,
            _change: Option<&AnyObject>,
            _context: *mut c_void,
        ) {
            let Some(p) = object.and_then(|o| o.downcast_ref::<NSProgress>()) else {
                return;
            };
            let now = Instant::now();
            let iv = self.ivars();
            if !due(iv.last.get(), now) {
                return;
            }
            iv.last.set(Some(now));
            let received = u64::try_from(p.completedUnitCount()).unwrap_or(0);
            let total = iv
                .expected
                .or_else(|| u64::try_from(p.totalUnitCount()).ok().filter(|t| *t > 0));
            iv.observer.progress(iv.id, received, total);
        }
    }
);

/// A download being watched.
pub(crate) struct Tracker {
    id: Uuid,
    progress: Retained<NSProgress>,
    watcher: Retained<Watcher>,
    observer: Rc<dyn DownloadObserver>,
}

/// Starts watching `download` if an observer is set; tells it the download started. Returns the
/// id the observer knows it by.
pub(crate) fn begin(
    download: &WKDownload,
    url: &Url,
    name: &str,
    expected: Option<u64>,
) -> Option<Uuid> {
    let observer = observer()?;
    let mtm = MainThreadMarker::new()?;
    let id = Uuid::new_v4();
    // A private window's data store is not persistent.
    // SAFETY: property getters on a live download, on the main thread.
    let private = unsafe { download.webView() }
        .is_some_and(|v| !unsafe { v.configuration().websiteDataStore().isPersistent() });
    observer.started(id, url, name, private);
    let this = Watcher::alloc(mtm).set_ivars(WatchIvars {
        id,
        observer: observer.clone(),
        last: Cell::new(None),
        expected,
    });
    // SAFETY: NSObject's designated initialiser.
    let watcher: Retained<Watcher> = unsafe { msg_send![super(this), init] };
    let progress = download.progress();
    // SAFETY: the watcher is removed in `end`, before it or the progress goes away.
    unsafe {
        progress.addObserver_forKeyPath_options_context(
            &watcher,
            &NSString::from_str(KEY),
            NSKeyValueObservingOptions::empty(),
            std::ptr::null_mut::<c_void>(),
        );
    }
    LIVE.with(|l| {
        l.borrow_mut().insert(
            id,
            (
                download.retain(),
                Tracker {
                    id,
                    progress,
                    watcher,
                    observer,
                },
            ),
        )
    });
    Some(id)
}

/// Starts a download the app runs itself (no `WKDownload`): tells the observer it started.
/// `cancel` runs when `cancel_download(id)` is called. Main thread only.
pub fn begin_custom(url: &Url, name: &str, private: bool, cancel: Rc<dyn Fn()>) -> Option<Uuid> {
    let observer = observer()?;
    let id = Uuid::new_v4();
    observer.started(id, url, name, private);
    CUSTOM.with(|c| c.borrow_mut().insert(id, (observer, cancel)));
    Some(id)
}

/// Progress of a custom download; ignored once it ended (late events after a cancel).
pub fn progress_custom(id: Uuid, received: u64, total: Option<u64>) {
    let o = CUSTOM.with(|c| c.borrow().get(&id).map(|(o, _)| o.clone()));
    if let Some(o) = o {
        o.progress(id, received, total);
    }
}

/// Ends a custom download; the first call wins.
pub fn end_custom(id: Uuid, result: Result<PathBuf, String>) {
    if let Some((o, _)) = CUSTOM.with(|c| c.borrow_mut().remove(&id)) {
        o.finished(id, result);
    }
}

/// Stops watching and reports how the download ended.
pub(crate) fn end(id: Uuid, result: Result<PathBuf, String>) {
    let Some((_, t)) = LIVE.with(|l| l.borrow_mut().remove(&id)) else {
        return;
    };
    // SAFETY: undoes exactly the registration made in `begin`.
    unsafe {
        t.progress
            .removeObserver_forKeyPath(&t.watcher, &NSString::from_str(KEY));
    }
    t.observer.finished(t.id, result);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_coalesced_to_ten_a_second() {
        let t0 = Instant::now();
        assert!(due(None, t0));
        assert!(!due(Some(t0), t0 + Duration::from_millis(40)));
        assert!(!due(Some(t0), t0 + Duration::from_millis(99)));
        assert!(due(Some(t0), t0 + Duration::from_millis(100)));
    }
}
