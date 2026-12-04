//! The process-wide ad blocker: the WebKit rule lists every page shares (private ones too), the
//! cosmetic engine built on first need, and the filter-list update timer.
//!
//! Startup: `ActiveRules::load` then `RuleLists::activate_cached`; on a miss, the bundled or
//! cached lists compile on a thread (nothing is fetched) and pages wait for them.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use onyx_adblock::{
    CosmeticEngine, Fetch, FilterListManager, Response, SCRIPTLET_RESOURCES, UreqFetcher,
    default_sources, page_script,
};
use onyx_engine_webkit::RuleLists;
use onyx_security::blocking::{
    ActiveRules, CHECK_EVERY_SECS, FIRST_CHECK_SECS, Refresh, chunk_ids, refresh,
};
use url::Url;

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
    });
    PROTECTION.with(|slot| *slot.borrow_mut() = Some(p.clone()));
    p.start();
    p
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

/// The first compile uses only what is on disk or bundled: no network before the first page.
struct NoFetch;

impl Fetch for NoFetch {
    fn fetch(&self, _: &str, _: Option<&str>, _: Option<&str>) -> Result<Response, onyx_adblock::Error> {
        Err(onyx_adblock::Error::Fetch("offline at startup".into()))
    }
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
                    report("rule lists ready (cached, 0 compiles)", me.started);
                } else {
                    me.update(false);
                }
            }),
        );
        self.schedule_check(FIRST_CHECK_SECS);
    }

    /// Refreshes the lists on a thread (`online`: fetch the due ones), then activates the
    /// result when it changed or nothing is active yet.
    fn update(&self, online: bool) {
        let manager = self.manager();
        let ready = self.lists.is_ready();
        std::thread::spawn(move || {
            let fetch: Box<dyn Fetch> = if online {
                Box::new(UreqFetcher::default())
            } else {
                Box::new(NoFetch)
            };
            match refresh(&manager, &*fetch, unix_now(), &[]) {
                Ok(r) if online && !r.failed.is_empty() => {
                    eprintln!("onyx: filter lists not updated: {}", r.failed.join(", "));
                    if !ready || !r.changed.is_empty() {
                        on_main(move |p| p.activate(r));
                    }
                }
                Ok(r) if !ready || !r.changed.is_empty() => on_main(move |p| p.activate(r)),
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
        });
    }

    fn activate(self: &Rc<Self>, r: Refresh) {
        let ids = chunk_ids(&r.sha, r.chunks.len());
        let chunks: Vec<(String, String)> = ids.iter().cloned().zip(r.chunks).collect();
        let me = self.clone();
        let (sha, count) = (r.sha, chunks.len());
        self.lists.activate_compiled(
            chunks,
            Box::new(move |result| match result {
                Ok(()) => {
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
                p.update(true);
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
