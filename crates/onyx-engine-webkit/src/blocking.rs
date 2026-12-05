//! Compiled content rule lists: one WebKit store on disk, one active set shared by every page
//! (private ones included). A page's main-frame navigation waits until a set is active, so the
//! first page never loads unblocked. A failed lookup or compile leaves the previous set active;
//! with none active it fails open (pages load unblocked), as does a 10 s wait. On a fresh
//! profile a small bundled baseline list is active within milliseconds ([`RuleLists::activate_baseline`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2_foundation::{NSArray, NSError, NSString, NSURL};
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserContentController};

/// The first line of the cosmetic script, so a page swaps only Onyx's own script. Must equal
/// `onyx_adblock::CONFIG_MARKER` (the app checks it).
pub const COSMETIC_MARKER: &str = "// Onyx Content Blocker Config\n";

/// A page's content controller and whether its current navigation is exempt from blocking.
struct Registered {
    controller: Weak<WKUserContentController>,
    exempt: bool,
}

/// How long a held navigation waits for rule lists before it proceeds unblocked.
const WAIT_LIMIT: Duration = Duration::from_secs(10);

thread_local! {
    /// Lists with a pending wait timer, by timer id (the dispatch block must be `Send`).
    static TIMERS: RefCell<HashMap<usize, std::rc::Weak<RuleLists>>> = RefCell::default();
    static NEXT_TIMER: Cell<usize> = const { Cell::new(0) };
}

/// One chunk's compile result, by its position.
type Compiled = (usize, Result<Retained<WKContentRuleList>, String>);

pub struct RuleLists {
    store: Retained<WKContentRuleListStore>,
    active: RefCell<Vec<Retained<WKContentRuleList>>>,
    ready: Cell<bool>,
    enabled: Cell<bool>,
    compiles: Cell<usize>,
    pages: RefCell<Vec<Registered>>,
    /// Navigations held until a set is active.
    waiting: RefCell<Vec<Box<dyn FnOnce()>>>,
    wait_limit: Cell<Duration>,
}

impl RuleLists {
    /// A store under `dir` (created if missing).
    pub fn new(mtm: MainThreadMarker, dir: &Path) -> Rc<RuleLists> {
        let _ = std::fs::create_dir_all(dir);
        let url =
            NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&dir.to_string_lossy()), true);
        // SAFETY: class method on the main thread with a valid file URL.
        let store = unsafe { WKContentRuleListStore::storeWithURL(Some(&url), mtm) }
            .expect("WebKit makes a rule list store for a directory");
        Rc::new(RuleLists {
            store,
            active: RefCell::default(),
            ready: Cell::new(false),
            enabled: Cell::new(true),
            compiles: Cell::new(0),
            pages: RefCell::default(),
            waiting: RefCell::default(),
            wait_limit: Cell::new(WAIT_LIMIT),
        })
    }

    /// True once a set is active, or while blocking is off: navigations no longer wait.
    pub fn is_ready(&self) -> bool {
        self.ready.get() || !self.enabled.get()
    }

    /// How many lists this value has compiled (a cache hit compiles none).
    pub fn compiles(&self) -> usize {
        self.compiles.get()
    }

    /// Sets how long held navigations wait before proceeding unblocked (default 10 s).
    pub fn set_wait_limit(&self, limit: Duration) {
        self.wait_limit.set(limit);
    }

    /// Gives up waiting for a set: marks the lists ready with whatever is active (possibly
    /// nothing) so held navigations proceed. A later successful compile still installs.
    pub fn fail_open(&self) {
        if self.ready.get() {
            return;
        }
        eprintln!("onyx: no rule lists available, loading pages without blocking");
        self.ready.set(true);
        self.release_waiting();
    }

    /// Turns blocking on or off for every page.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.set(on);
        self.apply_all();
        if self.is_ready() {
            self.release_waiting();
        }
    }

    /// Activates the lists already compiled under `ids`. `done(false)` if any is missing; then
    /// nothing changes.
    pub fn activate_cached(self: &Rc<Self>, ids: Vec<String>, done: Box<dyn FnOnce(bool)>) {
        let found: Rc<RefCell<Vec<Option<Retained<WKContentRuleList>>>>> =
            Rc::new(RefCell::new(Vec::new()));
        let total = ids.len();
        let done = Rc::new(Cell::new(Some(done)));
        if total == 0 {
            if let Some(d) = done.take() {
                d(false);
            }
            return;
        }
        for id in ids {
            let (found, done, me) = (found.clone(), done.clone(), self.clone());
            let block = RcBlock::new(move |list: *mut WKContentRuleList, _e: *mut NSError| {
                // SAFETY: WebKit passes a valid list or null, on the main thread.
                let list = unsafe { Retained::retain(list) };
                found.borrow_mut().push(list);
                if found.borrow().len() < total {
                    return;
                }
                let lists: Option<Vec<_>> = found.borrow_mut().drain(..).collect();
                let ok = lists.is_some();
                if let Some(lists) = lists {
                    me.install(lists);
                }
                if let Some(d) = done.take() {
                    d(ok);
                }
            });
            // SAFETY: the block is retained by WebKit until it runs on the main thread.
            unsafe {
                self.store
                    .lookUpContentRuleListForIdentifier_completionHandler(
                        Some(&NSString::from_str(&id)),
                        Some(&block),
                    )
            };
        }
    }

    /// Compiles `(id, json)` chunks and activates them, then removes every other list in the
    /// store. On any failure the previous set stays active and `done` gets the error.
    pub fn activate_compiled(
        self: &Rc<Self>,
        chunks: Vec<(String, String)>,
        done: Box<dyn FnOnce(Result<(), String>)>,
    ) {
        self.compile_and_install(chunks, true, done);
    }

    /// Compiles a small bundled list and activates it at once, so blocking works from the first
    /// request while the full lists compile. It is not pruned: the full set's activation
    /// removes it. A failure fails open, as for the full lists.
    pub fn activate_baseline(
        self: &Rc<Self>,
        id: &str,
        json: &str,
        done: Box<dyn FnOnce(Result<(), String>)>,
    ) {
        self.compile_and_install(vec![(id.to_owned(), json.to_owned())], false, done);
    }

    fn compile_and_install(
        self: &Rc<Self>,
        chunks: Vec<(String, String)>,
        prune: bool,
        done: Box<dyn FnOnce(Result<(), String>)>,
    ) {
        let total = chunks.len();
        let done = Rc::new(Cell::new(Some(done)));
        if total == 0 {
            if let Some(d) = done.take() {
                d(Err("no rule lists to compile".into()));
            }
            if self.active.borrow().is_empty() {
                self.fail_open();
            }
            return;
        }
        let ids: Rc<Vec<String>> = Rc::new(chunks.iter().map(|(id, _)| id.clone()).collect());
        let results: Rc<RefCell<Vec<Compiled>>> = Rc::default();
        for (n, (id, json)) in chunks.into_iter().enumerate() {
            self.compiles.set(self.compiles.get() + 1);
            let (results, done, me, ids) =
                (results.clone(), done.clone(), self.clone(), ids.clone());
            let block = RcBlock::new(move |list: *mut WKContentRuleList, err: *mut NSError| {
                // SAFETY: WebKit passes a valid list or null, and an error or null.
                let (list, err) = unsafe { (Retained::retain(list), err.as_ref()) };
                let r = list.ok_or_else(|| {
                    err.map(|e| e.localizedDescription().to_string())
                        .unwrap_or_else(|| "rule list didn't compile".into())
                });
                results.borrow_mut().push((n, r));
                if results.borrow().len() < total {
                    return;
                }
                let mut all = std::mem::take(&mut *results.borrow_mut());
                all.sort_by_key(|(n, _)| *n);
                let lists: Result<Vec<_>, String> = all.into_iter().map(|(_, r)| r).collect();
                if lists.is_err() && me.active.borrow().is_empty() {
                    me.fail_open();
                }
                let out = lists.map(|lists| {
                    me.install(lists);
                    if prune {
                        me.prune(&ids);
                    }
                });
                if let Some(d) = done.take() {
                    d(out);
                }
            });
            // SAFETY: the block is retained by WebKit until it runs on the main thread.
            unsafe {
                self.store
                    .compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                        Some(&NSString::from_str(&id)),
                        Some(&NSString::from_str(&json)),
                        Some(&block),
                    )
            };
        }
    }

    /// Removes every list in the store that is not in `keep`. Best effort.
    fn prune(&self, keep: &[String]) {
        let keep = keep.to_vec();
        let store = self.store.clone();
        let block = RcBlock::new(move |ids: *mut NSArray<NSString>| {
            // SAFETY: WebKit passes an array of identifiers or null.
            let Some(ids) = (unsafe { ids.as_ref() }) else {
                return;
            };
            for id in ids.iter() {
                if keep.contains(&id.to_string()) {
                    continue;
                }
                let noop = RcBlock::new(|_e: *mut NSError| {});
                // SAFETY: the block is retained by WebKit until it runs.
                unsafe {
                    store.removeContentRuleListForIdentifier_completionHandler(
                        Some(&id),
                        Some(&noop),
                    )
                };
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.store
                .getAvailableContentRuleListIdentifiers(Some(&block))
        };
    }

    fn install(&self, lists: Vec<Retained<WKContentRuleList>>) {
        *self.active.borrow_mut() = lists;
        self.ready.set(true);
        self.apply_all();
        self.release_waiting();
    }

    fn release_waiting(&self) {
        let waiting = std::mem::take(&mut *self.waiting.borrow_mut());
        for w in waiting {
            w();
        }
    }

    /// Runs `f` now if ready, else once a set becomes active.
    pub(crate) fn when_ready(self: &Rc<Self>, f: Box<dyn FnOnce()>) {
        if self.is_ready() {
            return f();
        }
        let first = self.waiting.borrow().is_empty();
        self.waiting.borrow_mut().push(f);
        if !first {
            return;
        }
        let id = NEXT_TIMER.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        TIMERS.with(|t| t.borrow_mut().insert(id, Rc::downgrade(self)));
        let when = DispatchTime::try_from(self.wait_limit.get()).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(lists) = TIMERS
                .with(|t| t.borrow_mut().remove(&id))
                .and_then(|w| w.upgrade())
            {
                lists.fail_open();
            }
        });
    }

    /// Adds a page's controller (once) and sets whether its navigation is exempt.
    pub(crate) fn apply(&self, controller: &WKUserContentController, exempt: bool) {
        let mut pages = self.pages.borrow_mut();
        pages.retain(|p| p.controller.load().is_some());
        let found = pages
            .iter_mut()
            .find(|p| p.controller.load().is_some_and(|c| &*c == controller));
        match found {
            Some(p) => p.exempt = exempt,
            None => pages.push(Registered {
                controller: Weak::from(controller),
                exempt,
            }),
        }
        drop(pages);
        self.apply_one(controller, exempt);
    }

    fn apply_all(&self) {
        let pages: Vec<_> = self
            .pages
            .borrow()
            .iter()
            .filter_map(|p| Some((p.controller.load()?, p.exempt)))
            .collect();
        for (c, exempt) in pages {
            self.apply_one(&c, exempt);
        }
    }

    fn apply_one(&self, controller: &WKUserContentController, exempt: bool) {
        // SAFETY: content controller mutation on the main thread. Onyx adds no other rule lists.
        unsafe {
            controller.removeAllContentRuleLists();
            if self.enabled.get() && !exempt {
                for list in self.active.borrow().iter() {
                    controller.addContentRuleList(list);
                }
            }
        }
    }
}
