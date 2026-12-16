//! The history service (one connection on the main thread, one on a worker for page text, read
//! passages and full-text reads) and the hooks that record visits, page text and what the user
//! read. A private tab records nothing.
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use onyx_history::{
    HistoryDb, MemoryHit, PAGE_TEXT_CAP, PageMatch, Passage, RETENTION_DAYS, Visit, parse_query,
};
use url::Url;

const DAY: i64 = 86_400;
/// Page-text matches fetched per search; the ranker shows fewer.
const MATCH_LIMIT: usize = 5;

type Done = Box<dyn FnOnce(u64, Vec<PageMatch>) + Send>;
type Recalled = Box<dyn FnOnce(Vec<MemoryHit>) + Send>;

enum Job {
    PageText {
        url: String,
        title: String,
        text: String,
        at: i64,
    },
    Passages {
        url: String,
        title: String,
        passages: Vec<Passage>,
        at: i64,
    },
    Search {
        query: String,
        token: u64,
        done: Done,
    },
    Recall {
        query: String,
        limit: usize,
        done: Recalled,
    },
    /// Pages were deleted: wipe what was read on them.
    Tidy,
    Sync(Sender<()>),
    #[cfg(test)]
    Gate(mpsc::Receiver<()>),
    Shutdown,
}

pub struct HistoryService {
    db: RefCell<HistoryDb>,
    jobs: Sender<Job>,
    worker: Mutex<Option<JoinHandle<()>>>,
    latest_search: Arc<AtomicU64>,
    /// The local zone's offset east of UTC in seconds, for "yesterday" and "last week" in searches.
    utc_offset: Arc<AtomicI32>,
    queued: AtomicUsize,
    dir: PathBuf,
    /// Keeps a test database's directory alive.
    _temp: Option<tempfile::TempDir>,
}

impl HistoryService {
    pub fn open(path: &Path, profile: &str) -> onyx_history::Result<Self> {
        Self::open_with(path, profile, None)
    }

    /// A throwaway database for tests. It lives in a temp directory, not in memory, because the
    /// worker needs a second connection to the same file.
    pub fn open_in_memory(profile: &str) -> onyx_history::Result<Self> {
        let temp = tempfile::tempdir().map_err(onyx_history::Error::Io)?;
        let path = temp.path().join("history.db");
        Self::open_with(&path, profile, Some(temp))
    }

    fn open_with(
        path: &Path,
        profile: &str,
        temp: Option<tempfile::TempDir>,
    ) -> onyx_history::Result<Self> {
        let main = HistoryDb::open(path, profile)?;
        let worker_db = HistoryDb::open(path, profile)?;
        let (jobs, rx) = mpsc::channel::<Job>();
        let latest_search = Arc::new(AtomicU64::new(0));
        let latest = latest_search.clone();
        let utc_offset = Arc::new(AtomicI32::new(0));
        let offset = utc_offset.clone();
        let worker = std::thread::Builder::new()
            .name("onyx-history".into())
            .spawn(move || {
                let mut db = worker_db;
                // Passages of deleted pages go in small batches while nothing else is asked for.
                let mut leftovers = true;
                loop {
                    let job = if leftovers {
                        match rx.try_recv() {
                            Ok(job) => job,
                            Err(mpsc::TryRecvError::Empty) => {
                                leftovers = db.drop_leftovers().is_ok_and(|n| n > 0);
                                continue;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => break,
                        }
                    } else {
                        match rx.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        }
                    };
                    match job {
                        Job::Tidy => leftovers = true,
                        // Best effort: a failed page-text write loses one page's words.
                        Job::PageText {
                            url,
                            title,
                            text,
                            at,
                        } => {
                            let _ = db.record_page_text(&url, &title, &text, at, false);
                        }
                        // Best effort too. A page whose address changed without a load (a
                        // single-page app) has no visit yet: reading it is one.
                        Job::Passages {
                            url,
                            title,
                            passages,
                            at,
                        } => {
                            if !db.has_url(&url).unwrap_or(true) {
                                let visit = Visit {
                                    url: &url,
                                    title: &title,
                                    at,
                                };
                                let _ = db.record_visit(&visit, false);
                            }
                            let _ = db.record_passages(&url, &title, &passages, at, false);
                        }
                        Job::Search { query, token, done } => {
                            // A newer query makes this one worthless: drop it silently.
                            if token >= latest.load(Ordering::SeqCst) {
                                let off = offset.load(Ordering::SeqCst);
                                done(
                                    token,
                                    db.search_read(&query, unix_now(), off, MATCH_LIMIT)
                                        .unwrap_or_default(),
                                );
                            }
                        }
                        Job::Recall { query, limit, done } => {
                            let q = parse_query(&query, unix_now(), offset.load(Ordering::SeqCst));
                            done(db.search_memory(&q, unix_now(), limit).unwrap_or_default());
                        }
                        Job::Sync(ack) => {
                            let _ = ack.send(());
                        }
                        #[cfg(test)]
                        Job::Gate(open) => {
                            let _ = open.recv();
                        }
                        Job::Shutdown => break,
                    }
                }
            })
            .map_err(onyx_history::Error::Io)?;
        Ok(Self {
            db: RefCell::new(main),
            jobs,
            worker: Mutex::new(Some(worker)),
            latest_search,
            utc_offset,
            queued: AtomicUsize::new(0),
            dir: path.parent().map(Path::to_path_buf).unwrap_or_default(),
            _temp: temp,
        })
    }

    /// The main-thread connection: the bar's synchronous path and visits.
    pub fn db(&self) -> &RefCell<HistoryDb> {
        &self.db
    }

    /// Sets the local zone (seconds east of UTC) that searches like "yesterday" are read in.
    pub fn set_utc_offset(&self, seconds: i32) {
        self.utc_offset.store(seconds, Ordering::SeqCst);
    }

    /// Searches what the user read (passages, then page text) on the worker, understanding
    /// sites and times in the query. `done` gets the answer unless a newer `token` was queued
    /// first. Tokens must grow with each query.
    pub fn search_text(&self, query: String, token: u64, done: Done) {
        self.latest_search.fetch_max(token, Ordering::SeqCst);
        self.send(Job::Search { query, token, done });
    }

    /// What the user read that bears on `query` (a question in their words), best first, at
    /// most `limit` pages with their best passage, for the assistant's answers. Runs on the
    /// worker; `done` is called there.
    pub fn recall(&self, query: String, limit: usize, done: Recalled) {
        self.send(Job::Recall { query, limit, done });
    }

    /// Pages left the history: the worker wipes the passages read on them that didn't go along.
    pub fn tidy(&self) {
        let _ = self.jobs.send(Job::Tidy);
    }

    /// Jobs queued to the worker so far (a test hook for the private-mode invariant).
    pub fn queued(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }

    /// Waits until the worker has finished everything queued before this call.
    pub fn sync(&self) {
        let (tx, rx) = mpsc::channel();
        if self.jobs.send(Job::Sync(tx)).is_ok() {
            let _ = rx.recv();
        }
    }

    /// Finishes queued work and joins the worker (the app calls this on quit).
    pub fn shutdown(self) {
        let _ = self.jobs.send(Job::Shutdown);
        if let Some(handle) = self.worker.lock().ok().and_then(|mut w| w.take()) {
            let _ = handle.join();
        }
    }

    fn send(&self, job: Job) {
        self.queued.fetch_add(1, Ordering::SeqCst);
        let _ = self.jobs.send(job);
    }
}

fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// How many read-passage messages one page may send per minute (the page script sends at most
/// about six; a page that floods is lying or broken).
pub const READS_PER_MINUTE: usize = 20;

/// Counts a page's read messages in the current minute.
#[derive(Default)]
pub struct ReadLimiter {
    minute: std::collections::HashMap<uuid::Uuid, (i64, usize)>,
}

impl ReadLimiter {
    /// Whether `tab` may send another message at `now` (seconds); counts it when it may.
    pub fn allow(&mut self, tab: uuid::Uuid, now: i64) -> bool {
        let slot = self.minute.entry(tab).or_insert((now, 0));
        if now - slot.0 >= 60 {
            *slot = (now, 0);
        }
        slot.1 += 1;
        slot.1 <= READS_PER_MINUTE
    }

    pub fn forget(&mut self, tab: uuid::Uuid) {
        self.minute.remove(&tab);
    }
}

pub struct PageRecorder {
    service: Rc<HistoryService>,
}

impl PageRecorder {
    pub fn new(service: Rc<HistoryService>) -> Self {
        Self { service }
    }

    /// Records a visit. `false`, with nothing written or queued, for a private tab or a URL that
    /// is not http(s) (`about:`, `onyx:`, `file:`, `javascript:`).
    pub fn on_commit(&self, url: &Url, title: &str, at: i64, private: bool) -> bool {
        if private || !is_web(url) {
            return false;
        }
        let visit = Visit {
            url: url.as_str(),
            title,
            at,
        };
        self.service
            .db
            .borrow_mut()
            .record_visit(&visit, false)
            .unwrap_or(false)
    }

    /// Queues a page's text for the full-text index, cut to `PAGE_TEXT_CAP` on a char boundary.
    /// The page must already have a history row. `false` when private or not http(s).
    pub fn on_page_text(
        &self,
        url: &Url,
        title: &str,
        text: String,
        at: i64,
        private: bool,
    ) -> bool {
        if private || !is_web(url) {
            return false;
        }
        let mut text = text;
        text.truncate(text.floor_char_boundary(PAGE_TEXT_CAP));
        self.service.send(Job::PageText {
            url: url.as_str().to_owned(),
            title: title.to_owned(),
            text,
            at,
        });
        true
    }

    /// Queues passages the user read on a page. `false`, with nothing queued, when private, not
    /// http(s), or there is nothing to store. A page without a visit (its address changed without
    /// a load) gets one, since reading it is visiting it.
    pub fn on_read_passages(
        &self,
        url: &Url,
        title: &str,
        passages: Vec<Passage>,
        at: i64,
        private: bool,
    ) -> bool {
        if private || !is_web(url) || passages.is_empty() {
            return false;
        }
        self.service.send(Job::Passages {
            url: url.as_str().to_owned(),
            title: title.to_owned(),
            passages,
            at,
        });
        true
    }

    /// Prunes history older than `RETENTION_DAYS`, at most once a day (the stamp is the file
    /// `last-prune` next to the database). Returns whether it ran.
    pub fn prune_if_due(&self, now: i64) -> bool {
        let stamp = self.service.dir.join("last-prune");
        let last = std::fs::read_to_string(&stamp)
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok());
        if last.is_some_and(|t| now - t < DAY) {
            return false;
        }
        if self
            .service
            .db
            .borrow_mut()
            .prune(RETENTION_DAYS, now)
            .is_err()
        {
            return false;
        }
        self.service.tidy();
        let _ = onyx_store::atomic::write(&stamp, now.to_string().as_bytes());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    fn setup() -> (Rc<HistoryService>, PageRecorder) {
        let s = Rc::new(HistoryService::open_in_memory("default").unwrap());
        let r = PageRecorder::new(s.clone());
        (s, r)
    }

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn text_hits(s: &HistoryService, q: &str) -> Vec<PageMatch> {
        s.sync();
        s.db().borrow().search_page_text(q, 10).unwrap()
    }

    #[test]
    fn commit_records_visit_and_repeat_increments() {
        let (s, r) = setup();
        assert!(r.on_commit(&u("https://a.test/x"), "A", 100, false));
        assert!(r.on_commit(&u("https://a.test/x"), "A", 200, false));
        let rows = s.db().borrow().recent(10, 0).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].visit_count, 2);
    }

    #[test]
    fn private_commit_records_nothing_and_enqueues_nothing() {
        let (s, r) = setup();
        let url = u("https://secret.test/");
        assert!(!r.on_commit(&url, "S", 1, true));
        assert!(!r.on_page_text(&url, "S", "hidden words".into(), 1, true));
        assert!(s.db().borrow().recent(10, 0).unwrap().is_empty());
        assert!(text_hits(&s, "hidden").is_empty());
        assert_eq!(s.queued(), 0);
    }

    #[test]
    fn non_web_schemes_are_not_recorded() {
        let (s, r) = setup();
        for raw in [
            "about:blank",
            "onyx://x",
            "file:///a",
            "javascript:alert(1)",
        ] {
            assert!(!r.on_commit(&u(raw), "t", 1, false), "{raw}");
            assert!(
                !r.on_page_text(&u(raw), "t", "words".into(), 1, false),
                "{raw}"
            );
        }
        assert!(s.db().borrow().recent(10, 0).unwrap().is_empty());
        assert_eq!(s.queued(), 0);
    }

    #[test]
    fn page_text_truncated_to_cap_on_char_boundary() {
        let (s, r) = setup();
        let url = u("https://t.test/");
        r.on_commit(&url, "T", 1, false);
        let mut text = format!("alpha {}", "x ".repeat(26_000)); // 52 KB of filler, past the 51,200-byte cap
        text.push_str("needle ");
        text.push_str(&"y".repeat(10_000));
        text.push('🦀'); // a 4-byte char at the very end
        assert!(text.len() > 60_000);
        assert!(r.on_page_text(&url, "T", text, 2, false));
        assert_eq!(text_hits(&s, "alpha").len(), 1);
        assert!(
            text_hits(&s, "needle").is_empty(),
            "text past the cap is not stored"
        );

        // A cut that would land inside a 4-byte char backs up instead of panicking.
        let url2 = u("https://t.test/2");
        r.on_commit(&url2, "T2", 1, false);
        let edge = format!("{}🦀", "z".repeat(PAGE_TEXT_CAP - 2));
        assert!(r.on_page_text(&url2, "T2", edge, 2, false));
        s.sync();
    }

    #[test]
    fn page_text_needs_a_history_row() {
        let (s, r) = setup();
        assert!(r.on_page_text(
            &u("https://never.test/"),
            "N",
            "ghost words".into(),
            1,
            false
        ));
        assert!(text_hits(&s, "ghost").is_empty());
    }

    #[test]
    fn newer_search_token_drops_older_job() {
        let (s, r) = setup();
        r.on_commit(&u("https://a.test/"), "A", 1, false);
        let (open, gate) = channel();
        s.send(Job::Gate(gate)); // hold the worker so both searches queue first
        let (tx, rx) = channel();
        for token in [1u64, 2] {
            let tx = tx.clone();
            s.search_text("a".into(), token, Box::new(move |t, _| tx.send(t).unwrap()));
        }
        open.send(()).unwrap();
        s.sync();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn worker_and_main_connections_do_not_deadlock() {
        let (s, r) = setup();
        let started = Instant::now();
        for i in 0..200 {
            let url = u(&format!("https://w.test/{i}"));
            r.on_commit(&url, "W", i, false);
            r.on_page_text(&url, "W", format!("word{i}"), i, false);
        }
        s.sync();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(s.db().borrow().recent(300, 0).unwrap().len(), 200);
        assert_eq!(text_hits(&s, "word199").len(), 1);
    }

    fn passage(text: &str, ms: u32) -> Passage {
        Passage {
            text: text.into(),
            heading: Some("Findings".into()),
            dwell_ms: ms,
        }
    }

    const READ: &str = "The engineered enzyme breaks the carbon fluorine bond at room temperature.";

    fn search(s: &HistoryService, q: &str) -> Vec<PageMatch> {
        let (tx, rx) = channel();
        s.search_text(q.into(), 1, Box::new(move |_, m| tx.send(m).unwrap()));
        s.sync();
        rx.try_recv().unwrap_or_default()
    }

    #[test]
    fn read_passages_are_found_and_jump_to_the_passage() {
        let (s, r) = setup();
        let url = u("https://news.test/pfas");
        r.on_commit(&url, "PFAS news", 100, false);
        assert!(r.on_read_passages(&url, "PFAS news", vec![passage(READ, 9000)], 100, false));
        let hits = search(&s, "carbon fluorine");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://news.test/pfas");
        assert!(
            hits[0]
                .open_url
                .starts_with("https://news.test/pfas#:~:text="),
            "{}",
            hits[0].open_url
        );
    }

    #[test]
    fn private_or_non_web_reading_records_nothing_and_enqueues_nothing() {
        let (s, r) = setup();
        let url = u("https://secret.test/");
        assert!(!r.on_read_passages(&url, "S", vec![passage(READ, 9000)], 1, true));
        assert!(!r.on_read_passages(&u("file:///a"), "S", vec![passage(READ, 9000)], 1, false));
        assert!(!r.on_read_passages(&url, "S", vec![], 1, false));
        assert_eq!(s.queued(), 0);
        assert!(s.db().borrow().recent(10, 0).unwrap().is_empty());
        assert!(search(&s, "fluorine").is_empty());
    }

    #[test]
    fn reading_a_page_without_a_load_records_the_visit() {
        let (s, r) = setup();
        let url = u("https://app.test/feed/42");
        assert!(r.on_read_passages(&url, "Feed", vec![passage(READ, 9000)], 50, false));
        s.sync();
        let rows = s.db().borrow().recent(10, 0).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, "https://app.test/feed/42");
        assert_eq!(search(&s, "enzyme").len(), 1);
    }

    #[test]
    fn searches_understand_the_local_day() {
        let (s, r) = setup();
        let url = u("https://a.test/");
        let now = unix_now();
        r.on_commit(&url, "A", now, false);
        r.on_read_passages(&url, "A", vec![passage(READ, 9000)], now, false);
        // Whatever the zone, something read a moment ago was read today and not yesterday.
        for off in [-11 * 3600, 0, 5 * 3600 + 1800, 14 * 3600] {
            s.set_utc_offset(off);
            assert_eq!(search(&s, "enzyme today").len(), 1, "{off}");
            assert!(search(&s, "enzyme yesterday").is_empty(), "{off}");
        }
    }

    #[test]
    fn recall_finds_passages_for_a_question_in_plain_words() {
        let (s, r) = setup();
        let url = u("https://news.test/pfas");
        r.on_commit(&url, "PFAS news", unix_now(), false);
        r.on_read_passages(
            &url,
            "PFAS news",
            vec![passage(READ, 9000)],
            unix_now(),
            false,
        );
        let (tx, rx) = channel();
        s.recall(
            "what did that article say breaks the carbon fluorine bond?".into(),
            4,
            Box::new(move |hits| tx.send(hits).unwrap()),
        );
        s.sync();
        let hits = rx.try_recv().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].passage.as_deref(), Some(READ));
        assert!(hits[0].open_url().contains("#:~:text="));
    }

    #[test]
    fn page_text_still_found_without_passages() {
        let (s, r) = setup();
        let url = u("https://snap.test/");
        r.on_commit(&url, "Snap", 1, false);
        r.on_page_text(
            &url,
            "Snap",
            "a quick look at tomato blight".into(),
            2,
            false,
        );
        let hits = search(&s, "blight");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].open_url, "https://snap.test/");
    }

    #[test]
    fn a_flooding_page_is_limited_per_minute() {
        let mut l = ReadLimiter::default();
        let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        assert!((0..READS_PER_MINUTE).all(|i| l.allow(a, 100 + i as i64 % 3)));
        assert!(!l.allow(a, 105), "over the limit");
        assert!(l.allow(b, 105), "another page is unaffected");
        assert!(l.allow(a, 161), "a new minute starts again");
        l.forget(a);
        assert!(l.allow(a, 162));
    }

    #[test]
    fn prune_runs_once_per_day() {
        let (_s, r) = setup();
        assert!(r.prune_if_due(1_000_000));
        assert!(!r.prune_if_due(1_000_000 + 3_600));
        assert!(r.prune_if_due(1_000_000 + DAY));
    }

    #[test]
    fn shutdown_joins_the_worker() {
        let (s, _r) = setup();
        drop(_r);
        let s = Rc::try_unwrap(s).ok().unwrap();
        s.shutdown();
    }
}
