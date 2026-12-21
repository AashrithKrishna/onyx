//! Fast downloads, the way Prism, IDM and aria2 do them: the file is fetched over several
//! connections at once, each writing straight into its place in the file. Pure Rust (ureq);
//! the app decides when to use it (`onyx-app-mac`, security host) and shows progress.
//!
//! Flow: `probe` (one ranged request) says whether the server allows it; then `start` runs the
//! download on its own threads and reports `Event`s; `Handle::cancel` stops it.

mod net;
pub mod plan;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use url::Url;

/// What the page sent with the request, so the server answers as it did for the page.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub url: Option<Url>,
    pub cookies: Option<String>,
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
}

/// The server's answer to a ranged request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The address after redirects; parts are fetched from here.
    pub final_url: Url,
    pub total: u64,
    /// ETag, else Last-Modified: sent as If-Range so a changed file is never mixed.
    pub validator: Option<String>,
}

/// Why `probe` said no; the app then lets the normal downloader do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotRanged {
    /// No 206 with a full Content-Range (no ranges, or unknown size).
    NoRanges,
    TooSmall,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Progress {
        received: u64,
        total: u64,
    },
    /// The spans safely on disk (synced), at most every 2 s and only when they changed; save
    /// them to resume later.
    Checkpoint(Vec<plan::Span>),
    /// The finished file, or why it failed. The partial file is kept only when the download can
    /// be resumed (network give-up, `suspend`); it is removed on cancel and when the file changed.
    Finished(Result<PathBuf, String>),
}

/// Stops a running download.
#[derive(Debug, Clone)]
pub struct Handle {
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) suspended: Arc<AtomicBool>,
}

impl Handle {
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Stops like `cancel` but keeps the `.part` file; ends with `Finished(Err("Interrupted"))`.
    pub fn suspend(&self) {
        self.suspended
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// `dest` + ".part".
pub fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// What the app saves to continue a download after a quit or a network give-up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResumeState {
    /// The original address, query kept.
    pub url: Url,
    pub final_url: Url,
    pub validator: Option<String>,
    pub total: u64,
    pub dest: PathBuf,
    pub done: Vec<plan::Span>,
}

impl ResumeState {
    /// Whether the server still has the same file (a validator is required; the final address
    /// may differ, e.g. a fresh CDN link).
    pub fn matches(&self, probe: &Probe) -> bool {
        self.validator.is_some() && self.validator == probe.validator && self.total == probe.total
    }

    pub fn part_path(&self) -> PathBuf {
        part_path(&self.dest)
    }
}

/// Files smaller than this go the normal way (splitting would not help).
pub const MIN_SIZE: u64 = 4 << 20;

/// Asks for byte 0 only. Blocking: call off the main thread.
pub fn probe(req: &Request) -> Result<Probe, NotRanged> {
    net::probe(req)
}

/// Downloads to `dest` (via `dest` + ".part", renamed at the end) on worker threads.
/// A non-empty `resume` (spans already in the existing `.part`) fetches only the gaps.
/// `on_event` is called from those threads, progress at most ten times a second.
pub fn start(
    req: Request,
    probe: Probe,
    dest: PathBuf,
    tuning: plan::Tuning,
    resume: Vec<plan::Span>,
    on_event: impl Fn(Event) + Send + Sync + 'static,
) -> Handle {
    let handle = Handle {
        cancelled: Arc::new(AtomicBool::new(false)),
        suspended: Arc::new(AtomicBool::new(false)),
    };
    net::start(
        req,
        probe,
        dest,
        tuning,
        resume,
        Arc::new(on_event),
        handle.cancelled.clone(),
        handle.suspended.clone(),
    );
    handle
}
