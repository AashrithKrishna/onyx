//! Live pages by tab: one WKWebView per awake tab, the sleeper that decides which to release,
//! and the cache their history state and snapshots go to.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;

use onyx_browser::sleeper::{Flags, Level, Rules, Sleeper};
use onyx_engine_webkit::{InactivePolicy, WebKitPage};
use onyx_store::pages::PageCache;
use url::Url;
use uuid::Uuid;

struct Live {
    page: Rc<WebKitPage>,
    dirty: bool,
    url: Option<Url>,
    title: String,
    /// The last failed load (its URL and reason), until the next load starts.
    failure: Option<(Option<Url>, String)>,
}

thread_local! {
    /// `tabs.sleep.never_sites`: sites the sleeper leaves awake.
    static NEVER_SLEEP: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Replaces the never-sleep list (the setting loaded or changed).
pub fn set_never_sleep(list: Vec<String>) {
    NEVER_SLEEP.with(|n| *n.borrow_mut() = list);
}

/// Work for the thread that writes extras records: one thread, so a delete never lands before
/// the write it follows.
enum Job {
    Write(PageCache, Uuid, String),
    Remove(PageCache, Uuid),
    Barrier(Sender<()>),
}

fn spawn_extras_writer(inflight: Arc<AtomicUsize>) -> Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    std::thread::spawn(move || {
        for job in rx {
            match job {
                Job::Write(cache, id, record) => {
                    if let Err(e) = cache.put_extras(id, record.as_bytes()) {
                        eprintln!("onyx: couldn't save a tab's typed text: {e}");
                    }
                }
                Job::Remove(cache, id) => cache.remove_extras(id),
                Job::Barrier(done) => {
                    let _ = done.send(());
                }
            }
            inflight.fetch_sub(1, Ordering::Relaxed);
        }
    });
    tx
}

pub struct Pages {
    live: HashMap<Uuid, Live>,
    /// (opener, tab it opened with `window.open`): the opener stays awake while that tab is live,
    /// since its `window.opener` link ends with the opener's page.
    openers: Vec<(Uuid, Uuid)>,
    cache: PageCache,
    sleeper: Sleeper,
    shown: Option<Uuid>,
    /// Tabs in the split group on screen: never put to sleep.
    visible_split: Vec<Uuid>,
    clock: Instant,
    /// When the user put each tab to sleep by hand (hovering it must not wake it at once).
    hand_slept: HashMap<Uuid, f64>,
    /// History writes still running, joined on quit so a just-released tab isn't lost.
    writes: RefCell<Vec<JoinHandle<()>>>,
    /// Tabs with an extras record (typed text, media position, zoom) written this session.
    extras_known: HashSet<Uuid>,
    extras_scanned: bool,
    extras_tx: RefCell<Option<Sender<Job>>>,
    extras_inflight: Arc<AtomicUsize>,
    /// Extras records read at wake, put back when the page finishes loading.
    pending_extras: HashMap<Uuid, String>,
}

impl Pages {
    pub fn new(cache: PageCache, rules: Rules) -> Pages {
        Pages {
            live: HashMap::new(),
            openers: Vec::new(),
            cache,
            sleeper: Sleeper::new(rules),
            shown: None,
            visible_split: Vec::new(),
            clock: Instant::now(),
            hand_slept: HashMap::new(),
            writes: RefCell::default(),
            extras_known: HashSet::new(),
            extras_scanned: false,
            extras_tx: RefCell::new(None),
            extras_inflight: Arc::new(AtomicUsize::new(0)),
            pending_extras: HashMap::new(),
        }
    }

    /// New sleep rules (the setting changed while the app runs).
    pub fn set_rules(&mut self, rules: Rules) {
        self.sleeper.set_rules(rules);
    }

    pub fn mark_hand_slept(&mut self, ids: &[Uuid]) {
        let now = self.now();
        self.hand_slept.extend(ids.iter().map(|id| (*id, now)));
    }

    /// Seconds since the user put `id` to sleep by hand, if they did.
    pub fn hand_slept_ago(&self, id: Uuid) -> Option<f64> {
        self.hand_slept.get(&id).map(|t| self.now() - t)
    }

    /// Seconds since launch: the sleeper's clock.
    pub fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    pub fn cache(&self) -> &PageCache {
        &self.cache
    }

    pub fn shown(&self) -> Option<Uuid> {
        self.shown
    }

    pub fn get(&self, id: Uuid) -> Option<Rc<WebKitPage>> {
        self.live.get(&id).map(|l| l.page.clone())
    }

    /// The tab whose live page draws in `view`.
    pub fn tab_of_view(&self, view: &objc2_web_kit::WKWebView) -> Option<Uuid> {
        self.live
            .iter()
            .find(|(_, l)| std::ptr::eq(l.page.web_view(), view))
            .map(|(id, _)| *id)
    }

    pub fn ids(&self) -> Vec<Uuid> {
        self.live.keys().copied().collect()
    }

    pub fn insert(&mut self, id: Uuid, page: Rc<WebKitPage>, url: Url) {
        let now = self.now();
        self.live.insert(
            id,
            Live {
                page,
                dirty: false,
                url: Some(url),
                title: String::new(),
                failure: None,
            },
        );
        if self.shown == Some(id) {
            self.sleeper.shown(id, now);
        } else {
            self.sleeper.woke(id, now);
        }
    }

    /// Moves the "shown" mark. The page going hidden gets the scheduling policy that keeps
    /// what the user still hears or shares running.
    pub fn set_shown(&mut self, id: Option<Uuid>) {
        let now = self.now();
        if let Some(old) = self.shown.take() {
            self.sleeper.hidden(old, now);
            if let Some(l) = self.live.get(&old) {
                let media = l.page.media();
                l.page.set_inactive_policy(if media.capture {
                    InactivePolicy::None
                } else if media.audio {
                    InactivePolicy::Throttle
                } else {
                    InactivePolicy::Suspend
                });
            }
        }
        self.shown = id;
        if let Some(id) = id.filter(|id| self.live.contains_key(id)) {
            self.sleeper.shown(id, now);
        }
    }

    /// Live tabs that may be put to sleep by hand: not on screen, not in the split on screen, and
    /// none the automatic sleeper protects (playing sound, capturing, or holding typed text).
    pub fn sleepable(&self) -> Vec<Uuid> {
        self.live
            .keys()
            .copied()
            .filter(|id| self.shown != Some(*id) && self.sleepable_if_hidden(*id))
            .collect()
    }

    /// Whether `id` could be put to sleep once it is not the shown tab: live, not in the split on
    /// screen, and not protected.
    pub fn sleepable_if_hidden(&self, id: Uuid) -> bool {
        self.live.get(&id).is_some_and(|l| {
            let media = l.page.media();
            !self.visible_split.contains(&id)
                && !media.audio
                && !media.capture
                && !l.dirty
                && !self
                    .openers
                    .iter()
                    .any(|(o, c)| *o == id && self.live.contains_key(c))
        })
    }

    /// The tabs of the split group on screen (empty when none).
    pub fn set_visible_split(&mut self, ids: Vec<Uuid>) {
        self.visible_split = ids;
    }

    /// Releases a page, saving its history state first. The shown page is never released.
    pub fn take(&mut self, id: Uuid) -> Option<Rc<WebKitPage>> {
        if self.shown == Some(id) {
            return None;
        }
        let live = self.live.remove(&id)?;
        self.sleeper.slept(id);
        self.save_state(id, &live.page, true);
        Some(live.page)
    }

    /// Releases a page whose tab is gone (closed). Its state is kept for Reopen.
    pub fn drop_closed(&mut self, id: Uuid) -> Option<Rc<WebKitPage>> {
        let live = self.live.remove(&id)?;
        self.sleeper.forget(id);
        if self.shown == Some(id) {
            self.shown = None;
        }
        self.save_state(id, &live.page, true);
        Some(live.page)
    }

    /// Releases a page and forgets its history and snapshot: they belong to another data
    /// store (the tab moved profile), so nothing of them is reused.
    pub fn discard(&mut self, id: Uuid) -> Option<Rc<WebKitPage>> {
        let live = self.live.remove(&id)?;
        self.sleeper.forget(id);
        if self.shown == Some(id) {
            self.shown = None;
        }
        self.cache.remove(id);
        Some(live.page)
    }

    /// Waits for the history writes of pages released a moment ago (one that is read straight
    /// after, such as a restore, must see them).
    pub fn finish_writes(&self) {
        let writes: Vec<_> = self.writes.borrow_mut().drain(..).collect();
        for w in writes {
            let _ = w.join();
        }
        self.wait_extras(Duration::from_secs(2));
    }

    /// Saves a live tab's history state in the background now (the memory coordinator's
    /// pre-save while the user is idle), so releasing it later costs nothing.
    pub fn presave_state(&self, id: Uuid) -> bool {
        let Some(l) = self.live.get(&id) else {
            return false;
        };
        self.save_state(id, &l.page, true);
        true
    }

    /// Queues `id`'s extras record for the writer thread (atomic write, in order with deletes).
    pub fn write_extras(&mut self, id: Uuid, record: String) {
        self.extras_known.insert(id);
        self.extras_job(Job::Write(self.cache.clone(), id, record));
    }

    /// Deletes `id`'s extras record (nothing left to keep, or the tab closed).
    pub fn drop_extras(&mut self, id: Uuid) {
        self.pending_extras.remove(&id);
        self.extras_known.remove(&id);
        self.extras_job(Job::Remove(self.cache.clone(), id));
    }

    /// Tabs with a record (this session's or an earlier one's, read from disk once) that
    /// `is_open` no longer knows: closed while asleep.
    pub fn closed_with_extras(&mut self, is_open: impl Fn(Uuid) -> bool) -> Vec<Uuid> {
        if !std::mem::replace(&mut self.extras_scanned, true) {
            let found = self.cache.extras_ids();
            self.extras_known.extend(found);
        }
        self.extras_known
            .iter()
            .copied()
            .filter(|id| !is_open(*id))
            .collect()
    }

    /// Reads `id`'s record for the page being made to restore once loaded, and deletes the file:
    /// a record is used once.
    pub fn expect_extras(&mut self, id: Uuid) {
        // A write queued a moment ago (sleep, then straight back) must have landed.
        if self.extras_inflight.load(Ordering::Relaxed) > 0 {
            self.wait_extras(Duration::from_millis(200));
        }
        if let Some(r) = self
            .cache
            .extras(id)
            .and_then(|b| String::from_utf8(b).ok())
        {
            self.pending_extras.insert(id, r);
            self.cache.remove_extras(id);
            self.extras_known.remove(&id);
        }
    }

    /// Hands a record to a live page that woke while its capture was on the way.
    pub fn set_pending_extras(&mut self, id: Uuid, record: String) {
        self.pending_extras.insert(id, record);
    }

    fn extras_job(&self, job: Job) {
        let mut tx = self.extras_tx.borrow_mut();
        let tx = tx.get_or_insert_with(|| spawn_extras_writer(self.extras_inflight.clone()));
        self.extras_inflight.fetch_add(1, Ordering::Relaxed);
        if tx.send(job).is_err() {
            self.extras_inflight.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Waits (at most `limit`) for the writer to finish what is queued.
    pub fn wait_extras(&self, limit: Duration) {
        let (done, wait) = std::sync::mpsc::channel();
        if self.extras_tx.borrow().is_some() {
            self.extras_job(Job::Barrier(done));
            let _ = wait.recv_timeout(limit);
        }
    }

    pub fn take_pending_extras(&mut self, id: Uuid) -> Option<String> {
        self.pending_extras.remove(&id)
    }

    fn save_state(&self, id: Uuid, page: &WebKitPage, background: bool) {
        let Some(state) = page.interaction_state() else {
            return;
        };
        let cache = self.cache.clone();
        let write = move || {
            if let Err(e) = cache.put_state(id, &state) {
                eprintln!("onyx: couldn't save a tab's history: {e}");
            }
        };
        if background {
            let mut writes = self.writes.borrow_mut();
            writes.retain(|w| !w.is_finished());
            writes.push(std::thread::spawn(write));
        } else {
            write();
        }
    }

    /// On quit: every awake page's history, plus the writes of pages released just before,
    /// finished before returning.
    pub fn save_all_states(&self) {
        for (id, l) in &self.live {
            self.save_state(*id, &l.page, false);
        }
        for w in self.writes.borrow_mut().drain(..) {
            let _ = w.join();
        }
        self.wait_extras(Duration::from_secs(2));
    }

    pub fn set_url(&mut self, id: Uuid, url: Url) {
        if let Some(l) = self.live.get_mut(&id) {
            l.url = Some(url);
        }
    }

    pub fn set_title(&mut self, id: Uuid, title: String) {
        if let Some(l) = self.live.get_mut(&id) {
            l.title = title;
        }
    }

    pub fn page_info(&self, id: Uuid) -> Option<(Option<Url>, String)> {
        self.live.get(&id).map(|l| (l.url.clone(), l.title.clone()))
    }

    pub fn set_failure(&mut self, id: Uuid, failure: Option<(Option<Url>, String)>) {
        if let Some(l) = self.live.get_mut(&id) {
            l.failure = failure;
        }
    }

    pub fn failure(&self, id: Uuid) -> Option<(Option<Url>, String)> {
        self.live.get(&id).and_then(|l| l.failure.clone())
    }

    /// `opener` opened tab `child` with a script (`window.open`, `target=_blank`).
    pub fn note_opener(&mut self, opener: Uuid, child: Uuid) {
        self.openers.retain(|(_, c)| self.live.contains_key(c));
        self.openers.push((opener, child));
    }

    pub fn set_dirty(&mut self, id: Uuid, dirty: bool) {
        if let Some(l) = self.live.get_mut(&id) {
            l.dirty = dirty;
        }
    }

    /// Reads audio and capture from WebKit so the sleeper decides on current facts.
    fn refresh_flags(&mut self) {
        for (id, l) in &self.live {
            let media = l.page.media();
            self.sleeper.set_flags(
                *id,
                Flags {
                    audio: media.audio,
                    capture: media.capture,
                    dirty_form: l.dirty,
                    // Extension pages come in step 8.
                    visible_split: self.visible_split.contains(id),
                    extension_page: false,
                    user_kept: onyx_engine::PageView::current_url(&*l.page)
                        .and_then(|u| u.host_str().map(str::to_owned))
                        .is_some_and(|h| {
                            NEVER_SLEEP
                                .with(|n| onyx_browser::sleeper::host_listed(&n.borrow(), &h))
                        }),
                },
            );
        }
    }

    pub fn due(&mut self) -> Vec<Uuid> {
        self.refresh_flags();
        self.sleeper.due(self.now())
    }

    pub fn on_pressure(&mut self, level: Level) -> Vec<Uuid> {
        self.refresh_flags();
        self.sleeper.on_pressure(level, self.now())
    }

    pub fn on_background(&mut self) -> Vec<Uuid> {
        self.refresh_flags();
        self.sleeper.on_background(self.now())
    }

    /// Seconds until the sleeper next has work, if ever.
    pub fn next_wait(&self) -> Option<f64> {
        let now = self.now();
        self.sleeper.next_deadline(now).map(|t| (t - now).max(1.0))
    }

    /// The WebContent PID of each awake tab.
    pub fn pids(&self) -> Vec<(Uuid, i32)> {
        self.live
            .iter()
            .filter_map(|(id, l)| Some((*id, l.page.web_process_id()?)))
            .collect()
    }
}
