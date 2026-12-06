//! The process-wide ad blocker: the WebKit rule lists every page shares (private ones too), the
//! cosmetic engine built on first need, and the filter-list update timer.
//!
//! Startup: `ActiveRules::load` then `RuleLists::activate_cached`; on a miss, the bundled or
//! cached lists compile on a thread (nothing is fetched); a bundled baseline list is active
//! at once, so the first page neither waits nor loads unblocked.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use onyx_adblock::{
    CosmeticEngine, Fetch, FilterListManager, SCRIPTLET_RESOURCES, UreqFetcher,
    default_sources, page_script,
};
use onyx_engine_webkit::RuleLists;
use onyx_security::blocking::{
    ActiveRules, CHECK_EVERY_SECS, FIRST_CHECK_SECS, Offline, Refresh, chunk_ids, refresh_in_helper,
    refresh_in_helper_now, refresh_with,
};
use url::Url;

/// A small precompiled-at-first-run list of the biggest ad networks (WebKit content blocker JSON).
const BASELINE_RULES: &str = include_str!("baseline_rules.json");
const BASELINE_ID: &str = "onyx-baseline-1";

type Reply = Box<dyn FnOnce(Option<String>)>;

enum Cosmetic {
    Idle,
    Building(Vec<(Url, Reply)>),
    Ready(Arc<CosmeticEngine>),
}

pub struct Protection {
    pub lists: Rc<RuleLists>,
    /// `ContentBlocker/`: the list manager's files, `active.json` and `rulelists/`.
    dir: PathBuf,
    cosmetic: RefCell<Cosmetic>,
    started: Instant,
    /// The full lists (not just the bundled baseline) are active.
    full: Cell<bool>,
    /// Whether a refresh is running, and whether another was asked for meanwhile.
    refresh: RefreshGuard,
}

/// One refresh at a time: a second one started over the first would compile the same lists
/// twice and race over the cache and `active.json`.
#[derive(Default)]
pub struct RefreshGuard {
    running: Cell<bool>,
    again: Cell<bool>,
}

impl RefreshGuard {
    /// True when the caller may start a refresh. When one is running it is noted (`again`), so the
    /// choice that asked is applied by one more refresh when this one ends.
    pub fn try_start(&self) -> bool {
        if self.running.replace(true) {
            self.again.set(true);
            return false;
        }
        true
    }

    /// The running refresh ended; true when another was asked for meanwhile.
    pub fn finish(&self) -> bool {
        self.running.set(false);
        self.again.replace(false)
    }

    pub fn running(&self) -> bool {
        self.running.get()
    }

    pub fn queued(&self) -> bool {
        self.again.get()
    }
}

thread_local! {
    static PROTECTION: RefCell<Option<Rc<Protection>>> = const { RefCell::new(None) };
}

/// The running protection, made and started on first use.
pub fn protection(mtm: MainThreadMarker, data_dir: &Path) -> Rc<Protection> {
    if let Some(p) = PROTECTION.with(|p| p.borrow().clone()) {
        return p;
    }
    let dir = data_dir.join("ContentBlocker");
    let p = Rc::new(Protection {
        lists: RuleLists::new(mtm, &dir.join("rulelists")),
        dir,
        cosmetic: RefCell::new(Cosmetic::Idle),
        started: Instant::now(),
        full: Cell::new(false),
        refresh: RefreshGuard::default(),
    });
    PROTECTION.with(|slot| *slot.borrow_mut() = Some(p.clone()));
    p.start();
    p
}

/// Unix seconds and (lists changed, lists failed); `None` counts when nothing could run.
pub type LastUpdate = (u64, Option<(usize, usize)>);

thread_local! {
    /// When the last online refresh ended and what it found: (lists changed, lists failed), or
    /// `None` when the helper and the fallback both failed.
    static LAST_UPDATE: Cell<Option<LastUpdate>> = const { Cell::new(None) };
}

/// The last online refresh of this run: Unix seconds and (changed, failed).
pub fn last_update() -> Option<LastUpdate> {
    LAST_UPDATE.with(Cell::get)
}

/// A list was switched on or off: saves the choice and makes the new set live.
pub fn lists_changed(mtm: MainThreadMarker, data_dir: &Path, disabled: &[String]) {
    let p = protection(mtm, data_dir);
    if let Err(e) = onyx_adblock::set_disabled(&p.dir, disabled) {
        return eprintln!("onyx: couldn't save the filter list choice: {e}");
    }
    p.update(false, false);
}

/// "Update now": fetches every list and makes them live. `false` (and nothing done) when a
/// refresh is already running.
pub fn update_now(mtm: MainThreadMarker, data_dir: &Path) -> bool {
    let p = protection(mtm, data_dir);
    if p.refresh.running() {
        return false;
    }
    p.update(true, true)
}

/// Whether a refresh is running, and whether one more waits behind it.
pub fn refresh_state() -> (bool, bool) {
    current().map_or((false, false), |p| (p.refresh.running(), p.refresh.queued()))
}

/// Each downloadable list, whether it is on, and when it was last checked.
pub fn list_status(mtm: MainThreadMarker, data_dir: &Path) -> Vec<onyx_adblock::ListStatus> {
    protection(mtm, data_dir).manager().status()
}

fn current() -> Option<Rc<Protection>> {
    PROTECTION.with(|p| p.borrow().clone())
}

/// Runs `f` with the protection on the main thread (from a worker thread).
fn on_main(f: impl FnOnce(&Rc<Protection>) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(p) = current() {
            f(&p);
        }
    });
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn report(what: &str, started: Instant) {
    if std::env::var_os("ONYX_REPORT_LAUNCH").is_some() {
        eprintln!("onyx: {what} {} ms after start", started.elapsed().as_millis());
    }
}

impl Protection {
    fn manager(&self) -> FilterListManager {
        FilterListManager::new(&self.dir, default_sources())
    }

    fn start(self: &Rc<Self>) {
        let cached = ActiveRules::load(&self.dir);
        let ids = cached.map(|a| a.chunk_ids).unwrap_or_default();
        let me = self.clone();
        self.lists.activate_cached(
            ids,
            Box::new(move |found| {
                if found {
                    me.full.set(true);
                    report("rule lists ready (cached, 0 compiles)", me.started);
                } else {
                    // The first page must not wait for the full compile: a small bundled list
                    // blocks the worst ad networks now; the full set replaces it when ready.
                    me.lists.activate_baseline(
                        BASELINE_ID,
                        BASELINE_RULES,
                        Box::new(|r| {
                            if let Err(e) = r {
                                eprintln!("onyx: baseline rule list didn't compile: {e}");
                            }
                        }),
                    );
                    me.update(false, false);
                }
            }),
        );
        self.schedule_check(FIRST_CHECK_SECS);
    }

    /// Refreshes the lists on a thread (`online`: fetch the due ones), then activates the
    /// result when it changed or nothing is active yet.
    /// `force` fetches every list now ("Update now"); either way the result goes live when the
    /// set of lists differs from the active one (a list was switched on or off).
    ///
    /// Returns whether it started: while one refresh runs another is not started over it (the
    /// choice that asked is applied by one more refresh when the first ends).
    fn update(&self, online: bool, force: bool) -> bool {
        if !self.refresh.try_start() {
            return false;
        }
        let manager = self.manager();
        let dir = self.dir.clone();
        // Not `is_ready`: the baseline makes that true before the full lists exist.
        let ready = self.full.get();
        std::thread::spawn(move || {
            // The helper process takes the compile's memory with it; in-process is the fallback.
            let helper = if force { refresh_in_helper_now(&dir) } else { refresh_in_helper(&dir, online) };
            let result = helper.or_else(|e| {
                eprintln!("onyx: list helper failed ({e}); refreshing in process");
                let fetch: Box<dyn Fetch> = if online {
                    Box::new(UreqFetcher::default())
                } else {
                    Box::new(Offline)
                };
                refresh_with(&manager, &*fetch, unix_now(), &[], force)
                    .map_err(|e| std::io::Error::other(e.to_string()))
            });
            // A different set of lists (one switched on or off) is not a "changed" list.
            let other_set = |r: &Refresh| ActiveRules::load(&dir).is_none_or(|a| a.sha != r.sha);
            let outcome = result.as_ref().ok().map(|r| (r.changed.len(), r.failed.len()));
            match result {
                Ok(r) if online && !r.failed.is_empty() => {
                    eprintln!("onyx: filter lists not updated: {}", r.failed.join(", "));
                    if !ready || !r.changed.is_empty() || other_set(&r) {
                        on_main(move |p| p.activate(r));
                    }
                }
                Ok(r) if !ready || !r.changed.is_empty() || other_set(&r) => on_main(move |p| p.activate(r)),
                Ok(_) => {}
                // Keeps the previous rules; the next tick tries again. With none active, pages
                // load unblocked meanwhile instead of waiting.
                Err(e) => {
                    eprintln!("onyx: filter list refresh failed: {e}");
                    if !ready {
                        on_main(|p| p.lists.fail_open());
                    }
                }
            }
            on_main(move |p| p.finished_update(online, outcome));
        });
        true
    }

    /// An online refresh ended: remember how it went and tell the Settings window.
    fn finished_update(&self, online: bool, outcome: Option<(usize, usize)>) {
        let again = self.refresh.finish();
        if online {
            LAST_UPDATE.with(|l| l.set(Some((unix_now(), outcome))));
        }
        crate::features::privacy::adlists::refresh();
        if again {
            self.update(false, false);
        }
    }

    fn activate(self: &Rc<Self>, r: Refresh) {
        let ids = chunk_ids(&r.sha, r.chunks.len());
        // Read here, one file each at its exact size; the compile hands them to WebKit.
        let texts: Result<Vec<String>, _> = r.chunks.iter().map(std::fs::read_to_string).collect();
        let texts = match texts {
            Ok(t) => t,
            Err(e) => return eprintln!("onyx: couldn't read the compiled rule lists: {e}"),
        };
        let chunks: Vec<(String, String)> = ids.iter().cloned().zip(texts).collect();
        let me = self.clone();
        let (sha, count) = (r.sha, chunks.len());
        self.lists.activate_compiled(
            chunks,
            Box::new(move |result| match result {
                Ok(()) => {
                    me.full.set(true);
                    report(&format!("rule lists ready ({count} chunks compiled)"), me.started);
                    *me.cosmetic.borrow_mut() = Cosmetic::Idle;
                    let active = ActiveRules {
                        sha,
                        chunk_ids: ids,
                    };
                    if let Err(e) = active.save(&me.dir) {
                        eprintln!("onyx: couldn't save the active rule lists: {e}");
                    }
                }
                Err(e) => eprintln!("onyx: rule lists didn't compile, keeping the old ones: {e}"),
            }),
        );
    }

    fn schedule_check(&self, secs: u64) {
        let when = DispatchTime::try_from(Duration::from_secs(secs)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, || {
            if let Some(p) = current() {
                p.update(true, false);
                p.schedule_check(CHECK_EVERY_SECS);
            }
        });
    }

    /// The cosmetic script for `url`; the first request builds the engine on a thread.
    pub fn cosmetic_script(&self, url: &Url, reply: Reply) {
        let mut state = self.cosmetic.borrow_mut();
        match &mut *state {
            Cosmetic::Ready(engine) => {
                let engine = engine.clone();
                drop(state);
                reply(page_script(&engine, url));
            }
            Cosmetic::Building(waiting) => waiting.push((url.clone(), reply)),
            Cosmetic::Idle => {
                *state = Cosmetic::Building(vec![(url.clone(), reply)]);
                drop(state);
                let manager = self.manager();
                std::thread::spawn(move || {
                    let engine = manager.cosmetic(&manager.load()).map(|mut e| {
                        if let Err(err) = e.use_resources(SCRIPTLET_RESOURCES) {
                            eprintln!("onyx: scriptlet resources didn't load: {err}");
                        }
                        Arc::new(e)
                    });
                    if let Err(e) = &engine {
                        eprintln!("onyx: cosmetic filters unavailable: {e}");
                    }
                    on_main(move |p| p.cosmetic_built(engine.ok()));
                });
            }
        }
    }

    fn cosmetic_built(&self, engine: Option<Arc<CosmeticEngine>>) {
        let next = match &engine {
            Some(e) => Cosmetic::Ready(e.clone()),
            None => Cosmetic::Idle,
        };
        let old = std::mem::replace(&mut *self.cosmetic.borrow_mut(), next);
        if let Cosmetic::Building(waiting) = old {
            for (url, reply) in waiting {
                reply(engine.as_ref().and_then(|e| page_script(e, &url)));
            }
        }
    }

    /// Memory is short: the engine is rebuilt (from its cache file) on the next need.
    pub fn drop_cosmetic(&self) {
        let mut state = self.cosmetic.borrow_mut();
        if matches!(*state, Cosmetic::Ready(_)) {
            *state = Cosmetic::Idle;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RefreshGuard;

    #[test]
    fn a_second_refresh_waits_for_the_first_and_runs_once_after() {
        let g = RefreshGuard::default();
        assert!(g.try_start());
        assert!(!g.try_start() && !g.try_start(), "no overlap");
        assert!(g.running() && g.queued());
        assert!(g.finish(), "one more was asked for");
        assert!(!g.running() && !g.queued());
        assert!(g.try_start() && !g.finish(), "nothing queued when nobody asked");
    }

    #[test]
    fn baseline_rules_are_block_rules_with_a_url_filter() {
        let rules: Vec<serde_json::Value> = serde_json::from_str(super::BASELINE_RULES).unwrap();
        assert!(rules.len() >= 10);
        for r in &rules {
            assert!(r["trigger"]["url-filter"].is_string());
            assert_eq!(r["action"]["type"], "block");
        }
        // Only ad networks: nothing a normal page needs to render.
        let all = super::BASELINE_RULES;
        for needed in ["gstatic", "youtube", "cloudflare", "googleapis.com\\"] {
            assert!(!all.contains(needed), "{needed}");
        }
    }
}
