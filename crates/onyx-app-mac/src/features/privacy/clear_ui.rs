//! Running a clear: the plan for a scope, the executor over a backend, the confirmation alert
//! and the live backend (WebKit stores, history db, favicon files).
//!
//! Nothing here runs unless the user chose a menu item and confirmed the alert.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2_app_kit::{NSAccessibility, NSAlert, NSAlertSecondButtonReturn, NSAlertStyle};
use objc2_foundation::NSString;
use onyx_engine_webkit::StoreChoice as StoreKey;
use onyx_privacy::clear::{
    CacheScope, ClearScope, CookieFacts, CookieScope, DataKind, StoreChoice, is_expired, kinds, risk,
    CookieRisk,
};

/// One step of a clear, applied to each chosen store (History and Favicons once).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Remove { kinds: Vec<DataKind>, hosts: Option<Vec<String>> },
    DeleteCookies(CookieFilter),
    History,
    Favicons,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CookieFilter {
    Expired,
    ThirdParty,
    HighRisk,
}

impl CookieFilter {
    pub fn accepts(&self, c: &CookieFacts, now: f64) -> bool {
        match self {
            CookieFilter::Expired => is_expired(c, now),
            CookieFilter::ThirdParty => c.third_party,
            CookieFilter::HighRisk => risk(c) == CookieRisk::High,
        }
    }
}

/// The scopes "Privacy cleanup" runs, in order.
pub fn cleanup_scopes() -> [ClearScope; 4] {
    [
        ClearScope::Cookies(CookieScope::Expired),
        ClearScope::Cookies(CookieScope::HighRisk),
        ClearScope::Cache(CacheScope::Stale),
        ClearScope::Cache(CacheScope::Memory),
    ]
}

pub fn plan(scope: &ClearScope) -> Vec<Step> {
    let remove = |hosts: Option<Vec<String>>| Step::Remove { kinds: kinds(scope), hosts };
    match scope {
        ClearScope::Cookies(CookieScope::ThisSite(s)) | ClearScope::Cache(CacheScope::ThisSite(s)) => {
            vec![remove(Some(vec![s.clone()]))]
        }
        ClearScope::Cookies(CookieScope::Expired) => vec![Step::DeleteCookies(CookieFilter::Expired)],
        ClearScope::Cookies(CookieScope::ThirdParty) => vec![Step::DeleteCookies(CookieFilter::ThirdParty)],
        ClearScope::Cookies(CookieScope::HighRisk) => vec![Step::DeleteCookies(CookieFilter::HighRisk)],
        ClearScope::Cache(CacheScope::Favicons) => vec![Step::Favicons],
        ClearScope::BrowsingHistory => vec![Step::History],
        ClearScope::PrivacyCleanup => cleanup_scopes().iter().flat_map(plan).collect(),
        _ => vec![remove(None)],
    }
}

/// What the app does for a step. Callbacks may run at once or later.
pub trait Backend {
    fn remove(&self, store: StoreKey, kinds: &[DataKind], hosts: Option<&[String]>, done: Box<dyn FnOnce(usize)>);
    fn delete_cookies(&self, store: StoreKey, filter: &CookieFilter, done: Box<dyn FnOnce(usize)>);
    fn clear_history(&self) -> bool;
    fn clear_favicons(&self) -> bool;
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub cookies: usize,
    pub ok: bool,
}

/// Runs `steps` against each of `stores` in turn. Website steps run per store; history and
/// favicons run once, however many stores there are.
pub fn execute(
    backend: Rc<dyn Backend>,
    stores: Vec<StoreKey>,
    steps: Vec<Step>,
    done: Box<dyn FnOnce(Outcome)>,
) {
    let mut jobs: Vec<(Option<StoreKey>, Step)> = Vec::new();
    for step in steps {
        match step {
            Step::History | Step::Favicons => jobs.push((None, step)),
            _ => jobs.extend(stores.iter().map(|s| (Some(*s), step.clone()))),
        }
    }
    jobs.reverse();
    let state = Rc::new(RefCell::new((jobs, Outcome { cookies: 0, ok: true }, Some(done))));
    next(backend, state);
}

type State = Rc<RefCell<(Vec<(Option<StoreKey>, Step)>, Outcome, Option<Box<dyn FnOnce(Outcome)>>)>>;

fn next(backend: Rc<dyn Backend>, state: State) {
    let job = state.borrow_mut().0.pop();
    let Some((store, step)) = job else {
        let (outcome, done) = {
            let mut s = state.borrow_mut();
            (s.1.clone(), s.2.take())
        };
        if let Some(done) = done {
            done(outcome);
        }
        return;
    };
    let (b, st) = (backend.clone(), state.clone());
    let cont = move |cookies: usize, ok: bool| {
        {
            let mut s = st.borrow_mut();
            s.1.cookies += cookies;
            s.1.ok &= ok;
        }
        next(b, st);
    };
    match (step, store) {
        (Step::Remove { kinds, hosts }, Some(store)) => {
            let counts_cookies = kinds == [DataKind::Cookies];
            backend.remove(store, &kinds, hosts.as_deref(), Box::new(move |n| cont(if counts_cookies { n } else { 0 }, true)));
        }
        (Step::DeleteCookies(f), Some(store)) => {
            backend.delete_cookies(store, &f, Box::new(move |n| cont(n, true)));
        }
        (Step::History, _) => {
            let ok = backend.clear_history();
            cont(0, ok);
        }
        (Step::Favicons, _) => {
            let ok = backend.clear_favicons();
            cont(0, ok);
        }
        // A website step without a store cannot happen (`execute` pairs them).
        _ => cont(0, false),
    }
}

/// The toast after a clear.
pub fn summary_text(scope: &ClearScope, site: Option<&str>, outcome: &Outcome) -> String {
    if !outcome.ok {
        return "Couldn't clear that.".to_owned();
    }
    let n = outcome.cookies;
    let cookies = format!("{n} cookie{}", if n == 1 { "" } else { "s" });
    let for_site = site.map(|s| format!(" for {s}")).unwrap_or_default();
    match scope {
        ClearScope::Cookies(_) | ClearScope::CookiesAndRefresh => format!("Cleared {cookies}{for_site}."),
        ClearScope::Cache(CacheScope::Favicons) => "Cleared saved site icons.".into(),
        ClearScope::Cache(_) => format!("Cleared cached data{for_site}."),
        ClearScope::BrowsingHistory => "Cleared browsing history.".into(),
        ClearScope::AllWebsiteData => "Cleared all website data.".into(),
        ClearScope::PrivacyCleanup => format!("Privacy cleanup cleared {cookies} and cached files."),
    }
}

/// A warning sheet on the window with Cancel as the default button; `then` runs only when
/// "Clear" was chosen. A sheet, so the other windows stay usable while it is up.
pub fn confirm(b: &Browser, title: &str, detail: &str, button: &str, then: Box<dyn FnOnce()>) {
    let alert = NSAlert::new(b.cx.mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(detail));
    // The first button is the default one (Return): Cancel, so a stray key press cannot clear.
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let clear = alert.addButtonWithTitle(&NSString::from_str(button));
    clear.setHasDestructiveAction(true);
    clear.setAccessibilityLabel(Some(&NSString::from_str(&format!("{button} (cannot be undone)"))));
    let then = Cell::new(Some(then));
    let handler = RcBlock::new(move |response: isize| {
        if response == NSAlertSecondButtonReturn
            && let Some(then) = then.take()
        {
            then();
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&b.window, Some(&handler));
}


// ---- the live backend -------------------------------------------------------------------

use std::path::PathBuf;

use onyx_privacy::clear::{ClearRequest, confirmation};
use onyx_privacy::sizes::registrable;

use crate::features::spaces::data_stores;
use crate::features::window::{Browser, WindowKind};

/// WebKit stores, the history database and the favicon files, for one explicit clear.
pub struct Live {
    pub data_dir: PathBuf,
    /// The current page's host, which decides what "third-party" means.
    pub page_host: Option<String>,
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl Backend for Live {
    fn remove(&self, store: StoreKey, kinds: &[DataKind], hosts: Option<&[String]>, done: Box<dyn FnOnce(usize)>) {
        onyx_engine_webkit::caps::data::remove(&data_stores().get(&store), kinds, hosts, done);
    }

    fn delete_cookies(&self, store: StoreKey, filter: &CookieFilter, done: Box<dyn FnOnce(usize)>) {
        let (filter, now) = (filter.clone(), now_secs());
        onyx_engine_webkit::caps::data::delete_cookies(
            &data_stores().get(&store),
            self.page_host.clone(),
            Box::new(move |c| filter.accepts(c, now)),
            done,
        );
    }

    fn clear_history(&self) -> bool {
        // What sleeping tabs kept of typed text is browsing data too.
        // Let queued record writes land first, or a file reappears after the clear.
        for b in crate::features::window::windows() {
            if let Ok(p) = b.pages.try_borrow() {
                p.wait_extras(std::time::Duration::from_millis(300));
            }
        }
        onyx_store::pages::PageCache::remove_all_extras(&self.data_dir.join("Pages"));
        crate::features::usage_trace::delete_history_in(&self.data_dir);
        let path = self.data_dir.join("History").join("history.db");
        if !path.exists() {
            return true;
        }
        let now = now_secs() as i64;
        let off = objc2_foundation::NSTimeZone::localTimeZone().secondsFromGMT() as i32;
        onyx_history::HistoryDb::open(&path, "default")
            .and_then(|mut db| db.clear(onyx_history::ClearRange::All, now, off))
            .map_err(|e| eprintln!("onyx: clearing history failed: {e}"))
            .is_ok()
    }

    fn clear_favicons(&self) -> bool {
        let dir = self.data_dir.join("Favicons");
        let Ok(entries) = std::fs::read_dir(&dir) else { return true };
        // Only the icon files we wrote (`*.png`), never anything else that might sit there.
        entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
            .map(|e| std::fs::remove_file(e.path()).is_ok())
            .collect::<Vec<_>>()
            .into_iter()
            .all(|ok| ok)
    }
}

/// The store a window's clears act on: its private store, else the shown tab's profile.
pub fn current_store(b: &Browser) -> StoreKey {
    match b.kind {
        WindowKind::Private(n) => StoreKey::Private(n),
        WindowKind::Normal => {
            let c = b.controller.borrow();
            let tree = c.tree();
            let space = c
                .selected()
                .and_then(|t| tree.space_id_of(t))
                .unwrap_or_else(|| c.current_space());
            StoreKey::Profile(tree.store_of(space).unwrap_or(space))
        }
    }
}

/// Every profile's store (and this window's private one), for the "In every profile" items.
pub fn every_store(b: &Browser) -> Vec<StoreKey> {
    let mut keys: Vec<StoreKey> = b
        .controller
        .borrow()
        .tree()
        .profiles()
        .into_iter()
        .map(|p| StoreKey::Profile(p.id))
        .collect();
    if let WindowKind::Private(n) = b.kind {
        keys.push(StoreKey::Private(n));
    }
    keys
}

fn profile_name(b: &Browser) -> String {
    match b.kind {
        WindowKind::Private(_) => "private window".to_owned(),
        WindowKind::Normal => {
            let c = b.controller.borrow();
            c.tree().profile_of_space(c.current_space()).map_or_else(|| "current".to_owned(), |p| p.name)
        }
    }
}

/// The current page's site (registrable domain) when it is http(s), for "this site" scopes.
pub fn current_site(b: &Browser) -> Option<String> {
    let url = b.current.borrow().clone()?;
    matches!(url.scheme(), "http" | "https")
        .then(|| url.host_str().map(registrable))
        .flatten()
}

/// Confirms, clears, toasts. `then` runs after a clear that finished (not after Cancel).
pub fn run(b: &Rc<Browser>, scope: ClearScope, choice: StoreChoice, then: Box<dyn FnOnce(&Outcome)>) {
    let site = current_site(b);
    // A "this site" scope without a page cannot run (the menu disables it too).
    if scope.site().is_none() && matches!(scope, ClearScope::Cookies(CookieScope::ThisSite(_)) | ClearScope::Cache(CacheScope::ThisSite(_))) {
        return;
    }
    let req = ClearRequest { scope: scope.clone(), store: choice };
    let host = b.current.borrow().as_ref().and_then(|u| u.host_str().map(str::to_owned));
    let c = confirmation(&req, site.as_deref(), host.as_deref(), &profile_name(b));
    let b2 = b.clone();
    confirm(
        b,
        &c.title,
        &c.detail,
        &c.button,
        Box::new(move || start(&b2, scope, choice, site, then)),
    );
}

fn start(
    b: &Rc<Browser>,
    scope: ClearScope,
    choice: StoreChoice,
    site: Option<String>,
    then: Box<dyn FnOnce(&Outcome)>,
) {
    let stores = match choice {
        StoreChoice::CurrentProfile => vec![current_store(b)],
        StoreChoice::EveryProfile => every_store(b),
    };
    let backend: Rc<dyn Backend> = Rc::new(Live { data_dir: b.cx.data_dir.clone(), page_host: site.clone() });
    let id = b.id;
    execute(
        backend,
        stores,
        plan(&scope),
        Box::new(move |outcome| {
            if let Some(b) = crate::features::window::find(id) {
                b.toast(&summary_text(&scope, scope.site().or(site.as_deref()), &outcome));
            }
            then(&outcome);
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
    }
    impl Backend for Fake {
        fn remove(&self, store: StoreKey, k: &[DataKind], hosts: Option<&[String]>, done: Box<dyn FnOnce(usize)>) {
            self.calls.borrow_mut().push(format!("remove {store:?} {k:?} {hosts:?}"));
            done(3)
        }
        fn delete_cookies(&self, store: StoreKey, f: &CookieFilter, done: Box<dyn FnOnce(usize)>) {
            self.calls.borrow_mut().push(format!("cookies {store:?} {f:?}"));
            done(2)
        }
        fn clear_history(&self) -> bool {
            self.calls.borrow_mut().push("history".into());
            true
        }
        fn clear_favicons(&self) -> bool {
            self.calls.borrow_mut().push("favicons".into());
            true
        }
    }

    fn run(scope: &ClearScope, stores: Vec<StoreKey>) -> (Vec<String>, Outcome) {
        let fake = Rc::new(Fake::default());
        let out = Rc::new(RefCell::new(None));
        let o = out.clone();
        execute(fake.clone(), stores, plan(scope), Box::new(move |r| *o.borrow_mut() = Some(r)));
        let calls = fake.calls.borrow().clone();
        let outcome = out.borrow_mut().take().expect("finished");
        (calls, outcome)
    }

    fn profile() -> StoreKey {
        StoreKey::Profile(uuid::Uuid::new_v4())
    }

    #[test]
    fn privacy_cleanup_runs_the_four_scopes() {
        assert_eq!(plan(&ClearScope::PrivacyCleanup).len(), 4);
        let (calls, _) = run(&ClearScope::PrivacyCleanup, vec![profile()]);
        assert_eq!(calls.len(), 4);
        assert!(calls[0].contains("Expired") && calls[1].contains("HighRisk"));
        assert!(calls[3].contains("MemoryCache"));
    }

    #[test]
    fn history_scope_never_calls_website_data() {
        let (calls, outcome) = run(&ClearScope::BrowsingHistory, vec![profile(), profile()]);
        assert_eq!(calls, ["history"]);
        assert!(outcome.ok);
        let (calls, _) = run(&ClearScope::Cache(CacheScope::Favicons), vec![profile()]);
        assert_eq!(calls, ["favicons"]);
    }

    #[test]
    fn every_profile_choice_runs_each_store_once() {
        let stores = vec![profile(), profile(), StoreKey::Profile(uuid::Uuid::new_v4())];
        let (calls, outcome) = run(&ClearScope::Cookies(CookieScope::All), stores.clone());
        assert_eq!(calls.len(), 3);
        for s in &stores {
            assert_eq!(calls.iter().filter(|c| c.contains(&format!("{s:?}"))).count(), 1);
        }
        assert_eq!(outcome.cookies, 9);
    }

    #[test]
    fn site_scope_passes_only_that_host() {
        let (calls, _) = run(&ClearScope::Cookies(CookieScope::ThisSite("a.test".into())), vec![profile()]);
        assert!(calls[0].contains("Some([\"a.test\"])"));
    }

    #[test]
    fn clear_summary_text_counts_and_names_site() {
        let one = Outcome { cookies: 1, ok: true };
        let scope = ClearScope::Cookies(CookieScope::ThisSite("example.com".into()));
        assert_eq!(summary_text(&scope, Some("example.com"), &one), "Cleared 1 cookie for example.com.");
        let many = Outcome { cookies: 14, ok: true };
        assert_eq!(summary_text(&scope, Some("example.com"), &many), "Cleared 14 cookies for example.com.");
        assert_eq!(summary_text(&scope, None, &Outcome { cookies: 0, ok: false }), "Couldn't clear that.");
    }

    #[test]
    fn all_website_data_plan_covers_every_kind() {
        let Step::Remove { kinds, hosts } = &plan(&ClearScope::AllWebsiteData)[0] else { panic!() };
        assert_eq!(kinds.len(), onyx_privacy::clear::ALL_KINDS.len());
        assert!(hosts.is_none());
    }

    #[test]
    fn cookie_filters_use_the_facts() {
        let c = |third, secure, expires| CookieFacts {
            name: "x".into(),
            domain: "a.test".into(),
            secure,
            http_only: false,
            same_site: None,
            third_party: third,
            session: false,
            expires,
            size: 1,
        };
        assert!(CookieFilter::Expired.accepts(&c(false, true, Some(1.0)), 2.0));
        assert!(!CookieFilter::Expired.accepts(&c(false, true, Some(3.0)), 2.0));
        assert!(CookieFilter::ThirdParty.accepts(&c(true, true, None), 0.0));
        assert!(CookieFilter::HighRisk.accepts(&c(true, false, None), 0.0));
    }
}
