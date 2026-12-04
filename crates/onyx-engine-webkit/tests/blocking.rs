//! Content rule lists on a real WKWebView, on the main thread.

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use onyx_engine::PageView;
use onyx_engine_webkit::{RuleLists, WebKitPage};
use support::*;

const RULES: &str = r#"[{"trigger":{"url-filter":"/ads/"},"action":{"type":"block"}}]"#;

/// Each page path pulls its own ad and content script: `/p` loads `/ads/p.js` and `/c/p.js`.
fn server() -> LocalServer {
    LocalServer::new(|path| {
        if path.ends_with(".js") {
            return http("200 OK", &[("Content-Type", "text/javascript")], b"1;");
        }
        let name = path.trim_start_matches('/');
        html(&format!(
            r#"<script src="/ads/{name}.js"></script><script src="/c/{name}.js"></script>ok"#
        ))
    })
}

fn compile(lists: &Rc<RuleLists>, id: &str, json: &str) -> Result<(), String> {
    let out: Rc<RefCell<Option<Result<(), String>>>> = Rc::default();
    let o = out.clone();
    lists.activate_compiled(
        vec![(id.into(), json.into())],
        Box::new(move |r| *o.borrow_mut() = Some(r)),
    );
    assert!(pump_until(30, || out.borrow().is_some()));
    out.borrow_mut().take().unwrap()
}

fn cached(lists: &Rc<RuleLists>, id: &str) -> bool {
    let out = Rc::new(Cell::new(None));
    let o = out.clone();
    lists.activate_cached(vec![id.into()], Box::new(move |b| o.set(Some(b))));
    assert!(pump_until(10, || out.get().is_some()));
    out.get().unwrap()
}

fn page_with(lists: &Rc<RuleLists>, host: TestHost) -> WebKitPage {
    let page = WebKitPage::new(main_thread());
    page.set_host(Rc::new(host));
    page.use_rule_lists(lists.clone());
    page
}

/// Loads `/name` and waits for its content script, so a blocked ad would have been asked for.
fn visit(page: &WebKitPage, s: &LocalServer, name: &str) {
    let events = record(page);
    assert!(load_and_wait(page, &events, &s.url(&format!("/{name}"))));
    assert!(pump_until(5, || s.requested(&format!("/c/{name}.js"))));
}

fn load_waits_for_rule_lists() {
    let dir = tempfile::tempdir().unwrap();
    let lists = RuleLists::new(main_thread(), dir.path());
    let s = server();
    let page = page_with(&lists, TestHost::default());
    let events = record(&page);
    page.load(&s.url("/first"));
    pump_for(700);
    assert!(s.requests().is_empty(), "nothing loads before the rules");
    assert!(!lists.is_ready());
    compile(&lists, "onyx.test.0", RULES).unwrap();
    assert!(pump_until(15, || count(
        &events,
        &onyx_engine::PageEvent::LoadFinished
    ) > 0));
    assert!(pump_until(5, || s.requested("/c/first.js")));
    assert!(!s.requested("/ads/first.js"));
}

fn failed_compile_with_no_lists_fails_open() {
    let dir = tempfile::tempdir().unwrap();
    let lists = RuleLists::new(main_thread(), dir.path());
    let s = server();
    let page = page_with(&lists, TestHost::default());
    let events = record(&page);
    page.load(&s.url("/stuck"));
    assert!(compile(&lists, "onyx.bad.0", "this is not json").is_err());
    assert!(lists.is_ready());
    assert!(pump_until(15, || count(
        &events,
        &onyx_engine::PageEvent::LoadFinished
    ) > 0));
    assert!(s.requested("/ads/stuck.js"), "nothing blocks without lists");
}

fn lists_that_never_arrive_release_held_navigations() {
    let dir = tempfile::tempdir().unwrap();
    let lists = RuleLists::new(main_thread(), dir.path());
    lists.set_wait_limit(std::time::Duration::from_millis(500));
    let s = server();
    let page = page_with(&lists, TestHost::default());
    let events = record(&page);
    page.load(&s.url("/slow"));
    assert!(pump_until(15, || count(
        &events,
        &onyx_engine::PageEvent::LoadFinished
    ) > 0));
    assert!(lists.is_ready());
}

fn second_open_reuses_store_entries() {
    let dir = tempfile::tempdir().unwrap();
    let first = RuleLists::new(main_thread(), dir.path());
    compile(&first, "onyx.test.0", RULES).unwrap();
    assert_eq!(first.compiles(), 1);
    let second = RuleLists::new(main_thread(), dir.path());
    assert!(cached(&second, "onyx.test.0"));
    assert_eq!(second.compiles(), 0);
    assert!(second.is_ready());
}

fn cached_miss_reports_false_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let lists = RuleLists::new(main_thread(), dir.path());
    assert!(!cached(&lists, "onyx.missing.0"));
    assert!(!lists.is_ready());
}

fn failed_compile_keeps_previous_lists() {
    let dir = tempfile::tempdir().unwrap();
    let lists = RuleLists::new(main_thread(), dir.path());
    compile(&lists, "onyx.good.0", RULES).unwrap();
    assert!(compile(&lists, "onyx.bad.0", "this is not json").is_err());
    let s = server();
    let page = page_with(&lists, TestHost::default());
    visit(&page, &s, "after");
    assert!(!s.requested("/ads/after.js"));
    // The good list is still in the store.
    let again = RuleLists::new(main_thread(), dir.path());
    assert!(cached(&again, "onyx.good.0"));
}

fn prune_removes_foreign_ids() {
    let dir = tempfile::tempdir().unwrap();
    let lists = RuleLists::new(main_thread(), dir.path());
    compile(&lists, "onyx.a.0", RULES).unwrap();
    compile(&lists, "onyx.b.0", RULES).unwrap();
    pump_for(500);
    let again = RuleLists::new(main_thread(), dir.path());
    assert!(!cached(&again, "onyx.a.0"));
    assert!(cached(&again, "onyx.b.0"));
}

fn exempt_navigation_drops_then_restores_lists() {
    let dir = tempfile::tempdir().unwrap();
    let lists = RuleLists::new(main_thread(), dir.path());
    compile(&lists, "onyx.test.0", RULES).unwrap();
    let s = server();
    let page = page_with(
        &lists,
        TestHost {
            exempt: Some(Box::new(|u| u.path() == "/signin")),
            ..TestHost::default()
        },
    );
    visit(&page, &s, "signin");
    assert!(s.requested("/ads/signin.js"), "exempt page is not blocked");
    visit(&page, &s, "news");
    assert!(!s.requested("/ads/news.js"), "blocking is back after it");
}

fn disabled_means_nothing_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let lists = RuleLists::new(main_thread(), dir.path());
    compile(&lists, "onyx.test.0", RULES).unwrap();
    lists.set_enabled(false);
    let s = server();
    let page = page_with(&lists, TestHost::default());
    visit(&page, &s, "off");
    assert!(s.requested("/ads/off.js"));
    lists.set_enabled(true);
    visit(&page, &s, "on");
    assert!(!s.requested("/ads/on.js"));
}

fn main() {
    run(
        "blocking",
        &[
            ("load_waits_for_rule_lists", load_waits_for_rule_lists),
            (
                "failed_compile_with_no_lists_fails_open",
                failed_compile_with_no_lists_fails_open,
            ),
            (
                "lists_that_never_arrive_release_held_navigations",
                lists_that_never_arrive_release_held_navigations,
            ),
            (
                "second_open_reuses_store_entries",
                second_open_reuses_store_entries,
            ),
            (
                "cached_miss_reports_false_and_changes_nothing",
                cached_miss_reports_false_and_changes_nothing,
            ),
            (
                "failed_compile_keeps_previous_lists",
                failed_compile_keeps_previous_lists,
            ),
            ("prune_removes_foreign_ids", prune_removes_foreign_ids),
            (
                "exempt_navigation_drops_then_restores_lists",
                exempt_navigation_drops_then_restores_lists,
            ),
            (
                "disabled_means_nothing_blocked",
                disabled_means_nothing_blocked,
            ),
        ],
    );
}
