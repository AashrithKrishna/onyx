//! Runs a download over several connections (`onyx_downloads::fast`) instead of letting WebKit
//! fetch it on one. The security host asks after the destination is chosen; if the server
//! allows ranges the app takes over and WebKit's own download is cancelled.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dispatch2::DispatchQueue;
use onyx_downloads::fast::{self, Event, Handle, ResumeState, plan::Tuning};
use onyx_engine::DownloadRequest;
use uuid::Uuid;

/// Hears how the download ended: the file's real path (a resumed download ends at its first
/// destination, not the one chosen for this run), or why it failed.
type Done = Box<dyn FnOnce(Result<PathBuf, String>)>;

thread_local! {
    /// The running downloads, so a test can stop them like a quit would.
    static RUNNING: RefCell<HashMap<Uuid, Handle>> = RefCell::default();
}

/// Stops every running fast download, keeping its `.part` and record, as quitting does.
/// For the self-test: the process itself must go on.
pub fn suspend_all() {
    RUNNING.with(|r| r.borrow().values().for_each(Handle::suspend));
}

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
                    let (path, resume, replaces) = continue_or_fresh(&url, path, &probe);
                    run(freq, probe, url, path, resume, replaces, private, done);
                    reply(true);
                }
                Err(_) => reply(false),
            }
        });
    });
}

/// A download the person resumed continues into its old destination from the saved spans, when
/// the server still has the same file; otherwise its leftovers go and this one starts afresh.
/// Returns where to save, the spans already on disk, and the list entry this download replaces.
fn continue_or_fresh(
    url: &url::Url,
    chosen: PathBuf,
    probe: &fast::Probe,
) -> (PathBuf, Vec<fast::plan::Span>, Option<Uuid>) {
    let Some((old, rec)) = super::resume::take_pending(url) else {
        return (chosen, Vec::new(), None);
    };
    if rec.matches(probe) && rec.part_path().exists() && !rec.dest.exists() {
        return (rec.dest, rec.done, Some(old));
    }
    if let Some(cx) = crate::context::context() {
        super::resume::discard(&cx.data_dir, old);
    }
    (chosen, Vec::new(), Some(old))
}

#[allow(clippy::too_many_arguments)]
fn run(
    freq: fast::Request,
    probe: fast::Probe,
    url: url::Url,
    path: PathBuf,
    resume: Vec<fast::plan::Span>,
    replaces: Option<Uuid>,
    private: bool,
    done: Done,
) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // The handle exists only after `start`, but a cancel may come at any time after `begin`.
    let handle: Rc<RefCell<Option<Handle>>> = Rc::default();
    // Set when the person cancelled, so the record goes and late checkpoints do not bring it back.
    let cancelled = Arc::new(AtomicBool::new(false));
    let (h, c) = (handle.clone(), cancelled.clone());
    let cancel: Rc<dyn Fn()> = Rc::new(move || {
        c.store(true, Ordering::Relaxed);
        if let Some(h) = h.borrow().as_ref() {
            h.cancel();
        }
    });
    let id = onyx_engine_webkit::begin_custom_download(&url, &name, private, cancel);
    let data_dir = crate::context::context().map(|c| c.data_dir.clone());
    if let (Some(old), Some(dir)) = (replaces, &data_dir) {
        // The old row and record give way to this run's.
        crate::features::downloads::store_io::with(|m| m.list.remove(old));
        super::resume::remove(dir, old);
    }
    // The record that lets a later launch continue this download: never for a private window,
    // and only with a validator, since without one a resume could not be matched.
    let template = ResumeState {
        url: freq.url.clone().unwrap_or_else(|| url.clone()),
        final_url: probe.final_url.clone(),
        validator: probe.validator.clone(),
        total: probe.total,
        dest: path.clone(),
        done: Vec::new(),
    };
    let record = match (id, data_dir, &probe.validator) {
        (Some(id), Some(dir), Some(_)) if !private => Some((id, dir)),
        _ => None,
    };
    if let Some((id, dir)) = &record
        && !resume.is_empty()
    {
        let _ = super::resume::write(
            dir,
            *id,
            &ResumeState {
                done: resume.clone(),
                ..template.clone()
            },
        );
    }
    let done = Arc::new(Mutex::new(Some(MainOnly(done))));
    let held = Arc::new((record, template, cancelled));
    let h = fast::start(freq, probe, path, Tuning::default(), resume, move |ev| {
        let (done, held) = (done.clone(), held.clone());
        DispatchQueue::main().exec_async(move || {
            let (record, template, cancelled) = &*held;
            let cancelled = cancelled.load(Ordering::Relaxed);
            match ev {
                Event::Progress { received, total } => {
                    if let Some(id) = id {
                        onyx_engine_webkit::progress_custom_download(id, received, Some(total));
                    }
                }
                Event::Checkpoint(spans) => {
                    if let (Some((id, dir)), false) = (record, cancelled) {
                        let _ = super::resume::write(
                            dir,
                            *id,
                            &ResumeState {
                                done: spans,
                                ..template.clone()
                            },
                        );
                    }
                }
                Event::Finished(result) => {
                    if let Some(id) = id {
                        RUNNING.with(|r| r.borrow_mut().remove(&id));
                    }
                    if let Some((id, dir)) = record {
                        // Kept only while a `.part` is left to continue (a give-up or a quit).
                        if result.is_ok() || cancelled || !template.part_path().exists() {
                            super::resume::discard(dir, *id);
                        }
                    }
                    // The shared tail first (quarantine, backups), then the list hears of it.
                    let shown = result.clone();
                    let taken = done.lock().ok().and_then(|mut d| d.take());
                    if let Some(done) = taken.map(MainOnly::into_inner) {
                        done(result);
                    }
                    if let Some(id) = id {
                        onyx_engine_webkit::end_custom_download(id, shown);
                    }
                }
            }
        });
    });
    if let Some(id) = id {
        RUNNING.with(|r| r.borrow_mut().insert(id, h.clone()));
    }
    *handle.borrow_mut() = Some(h);
}
