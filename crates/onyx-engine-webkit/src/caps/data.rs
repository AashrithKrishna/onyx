//! Website data of one `WKWebsiteDataStore`: what is stored, how big, and removal.
//!
//! Nothing here runs on its own: every function acts on the store it is given, only when the
//! app calls it for a user's explicit clear. Nothing lists the stores themselves.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSDate, NSHTTPCookie, NSSet, NSString};
use objc2_web_kit::{
    WKWebsiteDataRecord, WKWebsiteDataStore, WKWebsiteDataTypeCookies, WKWebsiteDataTypeDiskCache,
    WKWebsiteDataTypeFetchCache, WKWebsiteDataTypeIndexedDBDatabases,
    WKWebsiteDataTypeLocalStorage, WKWebsiteDataTypeMemoryCache,
    WKWebsiteDataTypeOfflineWebApplicationCache, WKWebsiteDataTypeServiceWorkerRegistrations,
    WKWebsiteDataTypeSessionStorage, WKWebsiteDataTypeWebSQLDatabases,
};
use onyx_privacy::clear::{CookieFacts, DataKind, SameSite, is_third_party, site_matches};
use onyx_privacy::sizes::DataRecordFacts;

use crate::private;

fn type_name(kind: DataKind) -> &'static NSString {
    // SAFETY: the WKWebsiteDataType constants are immutable extern statics.
    unsafe {
        match kind {
            DataKind::Cookies => WKWebsiteDataTypeCookies,
            DataKind::DiskCache => WKWebsiteDataTypeDiskCache,
            DataKind::MemoryCache => WKWebsiteDataTypeMemoryCache,
            DataKind::LocalStorage => WKWebsiteDataTypeLocalStorage,
            DataKind::SessionStorage => WKWebsiteDataTypeSessionStorage,
            DataKind::IndexedDb => WKWebsiteDataTypeIndexedDBDatabases,
            DataKind::WebSql => WKWebsiteDataTypeWebSQLDatabases,
            DataKind::ServiceWorkers => WKWebsiteDataTypeServiceWorkerRegistrations,
            DataKind::OfflineAppCache => WKWebsiteDataTypeOfflineWebApplicationCache,
            DataKind::FetchCache => WKWebsiteDataTypeFetchCache,
        }
    }
}

fn type_set(kinds: &[DataKind]) -> Retained<NSSet<NSString>> {
    let names: Vec<&NSString> = kinds.iter().map(|k| type_name(*k)).collect();
    NSSet::from_slice(&names)
}

fn kinds_of(record: &WKWebsiteDataRecord) -> BTreeSet<DataKind> {
    // SAFETY: property getter on a record WebKit just handed over.
    let types = unsafe { record.dataTypes() };
    onyx_privacy::clear::ALL_KINDS
        .iter()
        .copied()
        .filter(|k| types.containsObject(type_name(*k)))
        .collect()
}

fn facts(record: &WKWebsiteDataRecord) -> DataRecordFacts {
    DataRecordFacts {
        // SAFETY: property getter, as above.
        name: unsafe { record.displayName() }.to_string(),
        kinds: kinds_of(record),
        bytes: private::record_size(record),
        cookies: 0,
    }
}

fn to_vec(list: &NSArray<WKWebsiteDataRecord>) -> Vec<Retained<WKWebsiteDataRecord>> {
    list.iter().collect()
}

/// Fetches `fetch` records of the given kinds with the raw records, sizes when WebKit can.
fn fetch_raw(
    store: &WKWebsiteDataStore,
    kinds: &[DataKind],
    done: Box<dyn FnOnce(Vec<Retained<WKWebsiteDataRecord>>)>,
) {
    let done = RefCell::new(Some(done));
    let block = RcBlock::new(move |list: NonNull<NSArray<WKWebsiteDataRecord>>| {
        // SAFETY: WebKit passes a valid array for the duration of the call.
        let records = to_vec(unsafe { list.as_ref() });
        if let Some(done) = done.borrow_mut().take() {
            done(records);
        }
    });
    let types = type_set(kinds);
    if !private::fetch_records_with_sizes(store, &types, &block) {
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe { store.fetchDataRecordsOfTypes_completionHandler(&types, &block) };
    }
}

/// The records of `kinds` in `store`, with sizes where WebKit reports them (else `None`).
pub fn fetch_records(
    store: &WKWebsiteDataStore,
    kinds: &[DataKind],
    done: Box<dyn FnOnce(Vec<DataRecordFacts>)>,
) {
    fetch_raw(
        store,
        kinds,
        Box::new(move |records| done(records.iter().map(|r| facts(r)).collect())),
    );
}

/// Removes `kinds`. With `hosts`, only records whose name belongs to one of them (a host or a
/// subdomain of it, never a lookalike); with `None`, everything of those kinds. `done` gets
/// the number of records removed (all records for `None` is reported as 0: unknown).
pub fn remove(
    store: &WKWebsiteDataStore,
    kinds: &[DataKind],
    hosts: Option<&[String]>,
    done: Box<dyn FnOnce(usize)>,
) {
    let done = Rc::new(RefCell::new(Some(done)));
    let finish = {
        let done = done.clone();
        move |n: usize| {
            if let Some(d) = done.borrow_mut().take() {
                d(n)
            }
        }
    };
    if kinds.is_empty() {
        return finish(0);
    }
    let types = type_set(kinds);
    let Some(hosts) = hosts else {
        let block = RcBlock::new(move || finish(0));
        // SAFETY: valid set, date and block; WebKit runs the block on the main thread.
        unsafe {
            store.removeDataOfTypes_modifiedSince_completionHandler(
                &types,
                &NSDate::dateWithTimeIntervalSince1970(0.0),
                &block,
            )
        };
        return;
    };
    let hosts = hosts.to_vec();
    let store = store.retain_store();
    // Cookies are removed one by one, by exact domain match: WebKit's record removal groups by
    // registrable domain and was observed to leave host-only cookies behind.
    if kinds.contains(&DataKind::Cookies) {
        let rest: Vec<DataKind> = kinds
            .iter()
            .copied()
            .filter(|k| *k != DataKind::Cookies)
            .collect();
        let doomed = hosts.clone();
        let jar = store.clone();
        let then = store.clone();
        delete_cookies(
            &jar,
            None,
            Box::new(move |c| doomed.iter().any(|h| site_matches(&c.domain, h))),
            Box::new(move |cookies| {
                // Then WebKit's own cookie records for the site, for any the jar did not list.
                let again = then.clone();
                let hosts2 = hosts.clone();
                remove_records(
                    &then,
                    &[DataKind::Cookies],
                    hosts.clone(),
                    Box::new(move |_| {
                        remove(
                            &again,
                            &rest,
                            Some(&hosts2),
                            Box::new(move |n| finish(cookies + n)),
                        )
                    }),
                )
            }),
        );
        return;
    }
    remove_records(&store, kinds, hosts, Box::new(finish));
}

/// Removes the records of `kinds` whose name belongs to one of `hosts`; `done` gets how many.
fn remove_records(
    store: &Retained<WKWebsiteDataStore>,
    kinds: &[DataKind],
    hosts: Vec<String>,
    done: Box<dyn FnOnce(usize)>,
) {
    if kinds.is_empty() {
        return done(0);
    }
    let types = type_set(kinds);
    let store = store.clone();
    let done = Rc::new(RefCell::new(Some(done)));
    let finish = move |n: usize| {
        if let Some(d) = done.borrow_mut().take() {
            d(n)
        }
    };
    fetch_raw(
        &store.clone(),
        kinds,
        Box::new(move |records| {
            let matching: Vec<_> = records
                .into_iter()
                .filter(|r| {
                    // SAFETY: property getter on a record WebKit just handed over.
                    let name = unsafe { r.displayName() }.to_string();
                    hosts
                        .iter()
                        .any(|h| site_matches(&name, h) || site_matches(h, &name))
                })
                .collect();
            let n = matching.len();
            if n == 0 {
                return finish(0);
            }
            let list = NSArray::from_retained_slice(&matching);
            let block = RcBlock::new(move || finish(n));
            // SAFETY: valid set, array and block; the block runs on the main thread.
            unsafe {
                store.removeDataOfTypes_forDataRecords_completionHandler(&types, &list, &block)
            };
        }),
    );
}

trait RetainStore {
    fn retain_store(&self) -> Retained<WKWebsiteDataStore>;
}
impl RetainStore for WKWebsiteDataStore {
    fn retain_store(&self) -> Retained<WKWebsiteDataStore> {
        objc2::Message::retain(self)
    }
}

fn cookie_facts(c: &NSHTTPCookie, page_host: Option<&str>) -> CookieFacts {
    let domain = c.domain().to_string();
    let same_site = c
        .sameSitePolicy()
        .map(|p| p.to_string().to_ascii_lowercase())
        .and_then(|p| match p.as_str() {
            "lax" => Some(SameSite::Lax),
            "strict" => Some(SameSite::Strict),
            "none" => Some(SameSite::None),
            _ => None,
        });
    CookieFacts {
        name: c.name().to_string(),
        third_party: page_host.is_some_and(|h| is_third_party(&domain, h)),
        domain,
        secure: c.isSecure(),
        http_only: c.isHTTPOnly(),
        same_site,
        session: c.isSessionOnly(),
        expires: c.expiresDate().map(|d| d.timeIntervalSince1970()),
        size: (c.name().len() + c.value().len()) as u64,
    }
}

fn all_cookies(
    store: &WKWebsiteDataStore,
    done: impl FnOnce(Vec<Retained<NSHTTPCookie>>) + 'static,
) {
    let done = RefCell::new(Some(done));
    let block = RcBlock::new(move |list: NonNull<NSArray<NSHTTPCookie>>| {
        // SAFETY: WebKit passes a valid array for the duration of the call.
        let cookies: Vec<_> = unsafe { list.as_ref() }.iter().collect();
        if let Some(done) = done.borrow_mut().take() {
            done(cookies);
        }
    });
    // SAFETY: main thread; the block is retained by WebKit until it runs.
    unsafe { store.httpCookieStore().getAllCookies(&block) };
}

/// Every cookie in `store`. `page_host` sets `third_party` (relative to that page).
pub fn cookies(
    store: &WKWebsiteDataStore,
    page_host: Option<String>,
    done: Box<dyn FnOnce(Vec<CookieFacts>)>,
) {
    all_cookies(store, move |list| {
        done(
            list.iter()
                .map(|c| cookie_facts(c, page_host.as_deref()))
                .collect(),
        )
    });
}

/// Deletes the cookies `pred` accepts; `done` gets how many.
pub fn delete_cookies(
    store: &WKWebsiteDataStore,
    page_host: Option<String>,
    pred: Box<dyn Fn(&CookieFacts) -> bool>,
    done: Box<dyn FnOnce(usize)>,
) {
    let jar = store.retain_store();
    all_cookies(store, move |list| {
        let doomed: Vec<_> = list
            .into_iter()
            .filter(|c| pred(&cookie_facts(c, page_host.as_deref())))
            .collect();
        let n = doomed.len();
        if n == 0 {
            return done(0);
        }
        let left = Rc::new(RefCell::new((n, Some(done))));
        for c in doomed {
            let left = left.clone();
            let block = RcBlock::new(move || {
                let mut l = left.borrow_mut();
                l.0 -= 1;
                if l.0 == 0
                    && let Some(d) = l.1.take()
                {
                    d(n)
                }
            });
            // SAFETY: main thread; the block is retained by WebKit until it runs.
            unsafe {
                jar.httpCookieStore()
                    .deleteCookie_completionHandler(&c, Some(&block))
            };
        }
    });
}

/// Best effort: asks WebKit to drop the memory cache of `store`.
pub fn clear_memory_cache(store: &WKWebsiteDataStore, done: Box<dyn FnOnce(usize)>) {
    remove(store, &[DataKind::MemoryCache], None, done);
}
