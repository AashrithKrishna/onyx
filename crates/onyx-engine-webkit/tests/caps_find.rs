//! Find, zoom and the back/forward list on a local page. Main thread, no libtest harness.
#![cfg(target_os = "macos")]

mod support;

use onyx_engine::PageView;
use onyx_engine::caps::{PageFind, PageHistory, PageZoom};
use onyx_engine_webkit::WebKitPage;
use support::*;

fn page_with(
    body: &'static str,
) -> (
    WebKitPage,
    LocalServer,
    std::rc::Rc<std::cell::RefCell<Vec<onyx_engine::PageEvent>>>,
) {
    let server = LocalServer::new(move |path| html(&format!("<title>{path}</title>{body}")));
    let page = WebKitPage::with_store(main_thread(), &fresh_store());
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &server.url("/a")));
    (page, server, events)
}

fn fresh_store() -> objc2::rc::Retained<objc2_web_kit::WKWebsiteDataStore> {
    // SAFETY: class getter on the main thread.
    unsafe { objc2_web_kit::WKWebsiteDataStore::nonPersistentDataStore(main_thread()) }
}

fn find_reports_match_and_wraps() {
    let (p, _s, _e) = page_with("<p>alpha beta alpha</p>");
    for backwards in [false, true, false] {
        let m = wait(|d| p.find("alpha", backwards, true, d));
        assert!(m.matched);
    }
}

fn find_no_match_reports_false() {
    let (p, _s, _e) = page_with("<p>alpha</p>");
    assert!(!wait(|d| p.find("zzzz", false, true, d)).matched);
}

fn count_matches_caps_at_max() {
    let (p, _s, _e) = page_with(
        "<p>word word word word word word word word word word</p><script>document.body.innerHTML='<p>'+'word '.repeat(5000)+'</p>'</script>",
    );
    assert_eq!(wait(|d| p.count_matches("word", 1000, d)), 1000);
    assert_eq!(wait(|d| p.count_matches("word", 10_000, d)), 5000);
    assert_eq!(wait(|d| p.count_matches("", 10, d)), 0);
    assert_eq!(wait(|d| p.count_matches("nothere", 10, d)), 0);
}

fn zoom_round_trips_and_applies() {
    let (p, _s, _e) = page_with("<p>x</p>");
    p.set_zoom(1.5);
    assert!((p.zoom() - 1.5).abs() < 1e-9);
    p.set_zoom(9.0);
    assert!((p.zoom() - 2.0).abs() < 1e-9);
    assert_eq!(
        eval(&p, "String(window.devicePixelRatio)")
            .as_deref()
            .map(|s| s.starts_with('4') || s.starts_with('2')),
        Some(true)
    );
}

fn zoom_survives_load() {
    let (p, s, e) = page_with("<p>x</p>");
    p.set_zoom(1.25);
    assert!(load_and_wait(&p, &e, &s.url("/b")));
    assert!((p.zoom() - 1.25).abs() < 1e-9);
}

fn back_forward_lists_after_three_navigations() {
    let (p, s, e) = page_with("<p>x</p>");
    for path in ["/b", "/c"] {
        assert!(load_and_wait(&p, &e, &s.url(path)));
    }
    let back = p.back_list();
    assert_eq!(
        back.iter().map(|b| b.url.path()).collect::<Vec<_>>(),
        ["/b", "/a"]
    );
    assert!(p.forward_list().is_empty());
    assert_eq!(back[0].title.as_deref(), Some("/b"));
}

fn go_to_moves_back_two() {
    let (p, s, e) = page_with("<p>x</p>");
    for path in ["/b", "/c"] {
        assert!(load_and_wait(&p, &e, &s.url(path)));
    }
    assert!(!p.go_to(0) && !p.go_to(-3) && !p.go_to(1));
    let before = count(&e, &onyx_engine::PageEvent::LoadFinished);
    assert!(p.go_to(-2));
    assert!(pump_until(15, || count(
        &e,
        &onyx_engine::PageEvent::LoadFinished
    ) > before));
    assert_eq!(p.current_url().unwrap().path(), "/a");
    assert_eq!(
        p.forward_list()
            .iter()
            .map(|b| b.url.path().to_owned())
            .collect::<Vec<_>>(),
        ["/b", "/c"]
    );
}

fn main() {
    main_thread();
    run(
        "caps_find",
        &[
            ("find_reports_match_and_wraps", find_reports_match_and_wraps),
            ("find_no_match_reports_false", find_no_match_reports_false),
            ("count_matches_caps_at_max", count_matches_caps_at_max),
            ("zoom_round_trips_and_applies", zoom_round_trips_and_applies),
            ("zoom_survives_load", zoom_survives_load),
            (
                "back_forward_lists_after_three_navigations",
                back_forward_lists_after_three_navigations,
            ),
            ("go_to_moves_back_two", go_to_moves_back_two),
        ],
    );
}
