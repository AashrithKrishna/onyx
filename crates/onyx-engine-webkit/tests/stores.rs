//! Data store isolation. `harness = false`: WebKit needs the main thread, so this has its own
//! `main` and pumps the run loop until each callback fires (or 5 s pass).
#![cfg(target_os = "macos")]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{
    NSArray, NSDate, NSDictionary, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieName,
    NSHTTPCookiePath, NSHTTPCookieValue, NSRunLoop, NSString,
};
use objc2_web_kit::WKWebsiteDataStore;
use onyx_engine_webkit::{DataStores, StoreChoice};
use uuid::Uuid;

/// Pumps the main run loop until `done()` or 20 s (a loaded machine is slow).
fn pump(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }
}

fn set_probe(store: &WKWebsiteDataStore) {
    let name = NSString::from_str("onyx_probe");
    let value = NSString::from_str("1");
    let domain = NSString::from_str("example.com");
    let path = NSString::from_str("/");
    // SAFETY: immutable extern statics holding the property keys.
    let keys: [&NSString; 4] = unsafe {
        [
            NSHTTPCookieName,
            NSHTTPCookieValue,
            NSHTTPCookieDomain,
            NSHTTPCookiePath,
        ]
    };
    let values: [&AnyObject; 4] = [&name, &value, &domain, &path].map(|s| {
        let s: &NSString = s;
        let any: &AnyObject = s.as_ref();
        any
    });
    let props = NSDictionary::from_slices(&keys, &values);
    // SAFETY: the dictionary holds NSString values for NSString keys, as cookie properties.
    let cookie = unsafe { NSHTTPCookie::cookieWithProperties(&props) }.expect("valid cookie");
    let done = Rc::new(RefCell::new(false));
    let flag = Rc::clone(&done);
    let block = RcBlock::new(move || *flag.borrow_mut() = true);
    // SAFETY: main thread, valid cookie and block.
    unsafe {
        store
            .httpCookieStore()
            .setCookie_completionHandler(&cookie, Some(&block))
    };
    pump("setCookie", || *done.borrow());
}

fn cookie_names(store: &WKWebsiteDataStore) -> Vec<String> {
    let names: Rc<RefCell<Option<Vec<String>>>> = Rc::default();
    let sink = Rc::clone(&names);
    let block = RcBlock::new(move |cookies: std::ptr::NonNull<NSArray<NSHTTPCookie>>| {
        // SAFETY: WebKit passes a valid array for the duration of the call.
        let list = unsafe { cookies.as_ref() };
        *sink.borrow_mut() = Some(
            (0..list.count())
                .map(|i| list.objectAtIndex(i).name().to_string())
                .collect(),
        );
    });
    // SAFETY: main thread, valid block.
    unsafe { store.httpCookieStore().getAllCookies(&block) };
    pump("getAllCookies", || names.borrow().is_some());
    names.take().unwrap()
}

fn has_probe(store: &Retained<WKWebsiteDataStore>) -> bool {
    cookie_names(store).iter().any(|n| n == "onyx_probe")
}

fn fetch(stores: &DataStores) -> Vec<Uuid> {
    let out: Rc<RefCell<Option<Vec<Uuid>>>> = Rc::default();
    let sink = Rc::clone(&out);
    stores.fetch_all(Box::new(move |ids| *sink.borrow_mut() = Some(ids)));
    pump("fetch_all", || out.borrow().is_some());
    out.take().unwrap()
}

/// WebKit refuses to remove a store its network process still holds, which lasts a moment
/// after the last reference goes; retry for up to 20 s.
fn remove(stores: &DataStores, id: Uuid) -> bool {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if remove_once(stores, id) {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        pump_for(0.25);
    }
}

fn pump_for(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

fn remove_once(stores: &DataStores, id: Uuid) -> bool {
    let out: Rc<RefCell<Option<bool>>> = Rc::default();
    let sink = Rc::clone(&out);
    stores.remove(id, Box::new(move |ok| *sink.borrow_mut() = Some(ok)));
    pump("remove", || out.borrow().is_some());
    out.take().unwrap()
}

fn stores_isolate_and_share(stores: &DataStores) {
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    let store_a = stores.get(&StoreChoice::Profile(a));
    set_probe(&store_a);
    assert!(
        has_probe(&stores.get(&StoreChoice::Profile(a))),
        "a second get of A sees it"
    );
    assert!(
        !has_probe(&stores.get(&StoreChoice::Profile(b))),
        "B does not"
    );
    assert!(
        !has_probe(&stores.get(&StoreChoice::Private(1))),
        "private does not"
    );
    drop(store_a);
    stores.drop_private(1);
    for id in [a, b] {
        remove(stores, id);
    }
}

fn private_stores_are_per_window(stores: &DataStores) {
    let one = stores.get(&StoreChoice::Private(1));
    set_probe(&one);
    assert!(has_probe(&one));
    assert!(
        !has_probe(&stores.get(&StoreChoice::Private(2))),
        "other window"
    );
    drop(one);
    stores.drop_private(1);
    assert!(
        !has_probe(&stores.get(&StoreChoice::Private(1))),
        "after drop_private"
    );
    stores.drop_private(1);
    stores.drop_private(2);
}

fn fetch_all_lists_created_profiles(stores: &DataStores) {
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    for id in [a, b] {
        // Only create them: touching the cookie store keeps a network session open, and
        // WebKit refuses to remove a store while one is.
        stores.get(&StoreChoice::Profile(id));
    }
    let mut mine = stores.profiles();
    mine.sort();
    let mut expected = vec![a, b];
    expected.sort();
    assert_eq!(mine, expected);
    let ids = fetch(stores);
    assert!(
        ids.contains(&a) && ids.contains(&b),
        "fetch_all lists {ids:?}"
    );
    assert!(remove(stores, b), "remove B");
    let ids = fetch(stores);
    assert!(
        ids.contains(&a) && !ids.contains(&b),
        "B is gone from {ids:?}"
    );
    assert!(remove(stores, a), "remove A");
}

fn main() {
    let mtm = MainThreadMarker::new().expect("must run on the main thread");
    NSApplication::sharedApplication(mtm)
        .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let stores = DataStores::new(mtm);
    for (name, test) in [
        (
            "stores_isolate_and_share",
            stores_isolate_and_share as fn(&DataStores),
        ),
        (
            "private_stores_are_per_window",
            private_stores_are_per_window,
        ),
        (
            "fetch_all_lists_created_profiles",
            fetch_all_lists_created_profiles,
        ),
    ] {
        test(&stores);
        println!("test {name} ... ok");
    }
}
