//! Runs a download over several connections (`onyx_downloads::fast`) instead of letting WebKit
//! fetch it on one. The security host asks after the destination is chosen; if the server
//! allows ranges the app takes over and WebKit's own download is cancelled.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use dispatch2::DispatchQueue;
use onyx_downloads::fast::{self, Event, Handle, plan::Tuning};
use onyx_engine::DownloadRequest;

type Done = Box<dyn FnOnce(Result<(), String>)>;

/// Wraps a value only touched on the main queue, so it may cross `exec_async`.
struct MainOnly<T>(T);
impl<T> MainOnly<T> {
    // A method, so a closure captures the whole wrapper and not its non-Send field.
    fn into_inner(self) -> T {
        self.0
    }
}
// SAFETY: created on the main thread and only used inside a block that runs on the main queue.
unsafe impl<T> Send for MainOnly<T> {}

/// The request the fast downloader makes, or `None` when this download should go the normal way.
pub fn eligible(req: &DownloadRequest) -> Option<fast::Request> {
    let https = matches!(req.url.scheme(), "http" | "https");
    let big_enough = req.expected_len.is_none_or(|n| n >= fast::MIN_SIZE);
    if !https || !req.context.is_get() || !big_enough {
        return None;
    }
    let c = &req.context;
    Some(fast::Request {
        url: Some(req.url.clone()),
        cookies: c.cookies.clone(),
        referrer: c
            .referrer
            .clone()
            .or_else(|| c.page_url.as_ref().map(|u| u.to_string())),
        user_agent: c.user_agent.clone(),
    })
}

/// Probes off the main thread. On success starts the download to `path` and calls `reply(true)`
/// (the caller then tells WebKit to cancel); `done` hears how it ended. Otherwise `reply(false)`.
/// Main thread only; `reply` and `done` run on the main thread.
pub fn try_fast(
    req: &DownloadRequest,
    path: &Path,
    private: bool,
    done: Done,
    reply: Box<dyn FnOnce(bool)>,
) {
    let Some(freq) = eligible(req) else {
        return reply(false);
    };
    let (url, path) = (req.url.clone(), path.to_path_buf());
    let held = MainOnly((reply, done));
    std::thread::spawn(move || {
        let probe = fast::probe(&freq);
        DispatchQueue::main().exec_async(move || {
            let (reply, done) = held.into_inner();
            match probe {
                Ok(probe) => {
                    run(freq, probe, url, path, private, done);
                    reply(true);
                }
                Err(_) => reply(false),
            }
        });
    });
}

fn run(
    freq: fast::Request,
    probe: fast::Probe,
    url: url::Url,
    path: PathBuf,
    private: bool,
    done: Done,
) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // The handle exists only after `start`, but a cancel may come at any time after `begin`.
    let handle: Rc<RefCell<Option<Handle>>> = Rc::default();
    let h = handle.clone();
    let cancel: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(h) = h.borrow().as_ref() {
            h.cancel();
        }
    });
    let id = onyx_engine_webkit::begin_custom_download(&url, &name, private, cancel);
    let done = Arc::new(Mutex::new(Some(MainOnly(done))));
    let h = fast::start(freq, probe, path, Tuning::default(), move |ev| {
        let done = done.clone();
        DispatchQueue::main().exec_async(move || {
            match ev {
                Event::Progress { received, total } => {
                    if let Some(id) = id {
                        onyx_engine_webkit::progress_custom_download(id, received, Some(total));
                    }
                }
                Event::Finished(result) => {
                    // The shared tail first (quarantine, backups), then the list hears of it.
                    let shown = result.clone();
                    let taken = done.lock().ok().and_then(|mut d| d.take());
                    if let Some(done) = taken.map(MainOnly::into_inner) {
                        done(result.map(|_| ()));
                    }
                    if let Some(id) = id {
                        onyx_engine_webkit::end_custom_download(id, shown);
                    }
                }
            }
        });
    });
    *handle.borrow_mut() = Some(h);
}
