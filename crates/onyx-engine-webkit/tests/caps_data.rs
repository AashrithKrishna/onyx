//! Website data of a throwaway store: records, removal for one site, lookalikes, kinds.
//! Main thread, no libtest harness. Only non-persistent stores are used.
#![cfg(target_os = "macos")]

mod support;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSDictionary, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieName, NSHTTPCookiePath,
    NSHTTPCookieValue, NSString,
};
use objc2_web_kit::WKWebsiteDataStore;
use onyx_engine_webkit::WebKitPage;
use onyx_engine_webkit::caps::data;
use onyx_privacy::clear::{ALL_KINDS, DataKind};
use support::*;

fn store() -> Retained<WKWebsiteDataStore> {
    // SAFETY: class getter on the main thread.
    unsafe { WKWebsiteDataStore::nonPersistentDataStore(main_thread()) }
}

fn set_cookie(store: &WKWebsiteDataStore, domain: &str, name: &str) {
    let (n, v, d, p) = (
        NSString::from_str(name),
        NSString::from_str("1"),
        NSString::from_str(domain),
        NSString::from_str("/"),
    );
    // SAFETY: immutable extern statics holding the property keys.
    let keys: [&NSString; 4] = unsafe {
        [
            NSHTTPCookieName,
            NSHTTPCookieValue,
            NSHTTPCookieDomain,
            NSHTTPCookiePath,
        ]
    };
    let vals: [&AnyObject; 4] = [&n, &v, &d, &p].map(|s| {
        let s: &NSString = s;
        let a: &AnyObject = s.as_ref();
        a
    });
    let props = NSDictionary::from_slices(&keys, &vals);
    // SAFETY: NSString values for NSString keys, as cookie properties.
    let cookie = unsafe { NSHTTPCookie::cookieWithProperties(&props) }.expect("valid cookie");
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let f = done.clone();
    let block = block2::RcBlock::new(move || f.set(true));
    // SAFETY: main thread, valid cookie and block.
    unsafe {
        store
            .httpCookieStore()
            .setCookie_completionHandler(&cookie, Some(&block))
    };
    assert!(pump_until(10, || done.get()), "cookie not set");
}

fn names(store: &WKWebsiteDataStore, kinds: &[DataKind]) -> Vec<String> {
    let mut v: Vec<String> = wait(|d| data::fetch_records(store, kinds, d))
        .into_iter()
        .map(|r| r.name)
        .collect();
    v.sort();
    v
}

fn has(names: &[String], host: &str) -> bool {
    names
        .iter()
        .any(|n| n == host || n.ends_with(&format!(".{host}")))
}

fn records_include_site_after_cookie_set() {
    let s = store();
    set_cookie(&s, "site-one.test", "a");
    let n = names(&s, &[DataKind::Cookies]);
    assert!(has(&n, "site-one.test"), "{n:?}");
    let sizes = wait(|d| data::fetch_records(&s, &[DataKind::Cookies], d));
    println!(
        "note: sizes reported: {:?}",
        sizes.iter().map(|r| r.bytes).collect::<Vec<_>>()
    );
}

fn remove_for_host_leaves_other_hosts() {
    let s = store();
    set_cookie(&s, "site-one.test", "a");
    set_cookie(&s, "site-two.test", "b");
    let removed =
        wait(|d| data::remove(&s, &[DataKind::Cookies], Some(&["site-one.test".into()]), d));
    assert!(removed >= 1);
    let n = names(&s, &[DataKind::Cookies]);
    assert!(
        !has(&n, "site-one.test") && has(&n, "site-two.test"),
        "{n:?} removed={removed}"
    );
}

fn lookalike_host_not_removed() {
    let s = store();
    set_cookie(&s, "site-one.test", "a");
    set_cookie(&s, "notsite-one.test", "b");
    wait(|d| data::remove(&s, &[DataKind::Cookies], Some(&["site-one.test".into()]), d));
    let n = names(&s, &[DataKind::Cookies]);
    assert!(
        has(&n, "notsite-one.test") && !n.iter().any(|x| x == "site-one.test"),
        "{n:?}"
    );
}

fn remove_all_cookies_keeps_local_storage() {
    let s = store();
    let server = LocalServer::new(|_| {
        html("<script>localStorage.setItem('k','v');document.cookie='c=1'</script>hi")
    });
    let page = WebKitPage::with_store(main_thread(), &s);
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &server.url("/")));
    assert!(has(&names(&s, &[DataKind::LocalStorage]), "127.0.0.1"));
    let recs = wait(|d| data::fetch_records(&s, &[DataKind::LocalStorage, DataKind::Cookies], d));
    println!(
        "note: local page sizes: {:?}",
        recs.iter()
            .map(|r| (r.name.clone(), r.bytes))
            .collect::<Vec<_>>()
    );
    wait(|d| data::remove(&s, &[DataKind::Cookies], None, d));
    assert!(has(&names(&s, &[DataKind::LocalStorage]), "127.0.0.1"));
    let cookies = wait(|d| data::cookies(&s, None, d));
    assert!(cookies.is_empty(), "{} cookies left", cookies.len());
}

fn non_persistent_store_is_empty_and_clearable() {
    let s = store();
    assert!(names(&s, &ALL_KINDS).is_empty());
    set_cookie(&s, "site-one.test", "a");
    assert!(!names(&s, &ALL_KINDS).is_empty());
    wait(|d| data::remove(&s, &ALL_KINDS, None, d));
    assert!(names(&s, &ALL_KINDS).is_empty());
}

fn delete_cookies_by_predicate_counts() {
    let s = store();
    set_cookie(&s, "site-one.test", "keep");
    set_cookie(&s, "site-one.test", "drop");
    let n = wait(|d| data::delete_cookies(&s, None, Box::new(|c| c.name == "drop"), d));
    assert_eq!(n, 1);
    let left = wait(|d| data::cookies(&s, Some("site-one.test".into()), d));
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "keep");
    assert!(!left[0].third_party);
}

fn main() {
    main_thread();
    run(
        "caps_data",
        &[
            (
                "records_include_site_after_cookie_set",
                records_include_site_after_cookie_set,
            ),
            (
                "remove_for_host_leaves_other_hosts",
                remove_for_host_leaves_other_hosts,
            ),
            ("lookalike_host_not_removed", lookalike_host_not_removed),
            (
                "remove_all_cookies_keeps_local_storage",
                remove_all_cookies_keeps_local_storage,
            ),
            (
                "non_persistent_store_is_empty_and_clearable",
                non_persistent_store_is_empty_and_clearable,
            ),
            (
                "delete_cookies_by_predicate_counts",
                delete_cookies_by_predicate_counts,
            ),
        ],
    );
}
