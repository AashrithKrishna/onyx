//! Fetching a document with the cookies of a website data store, for the host's own viewers (the
//! PDF viewer): a PDF behind a login downloads as it would in the page. No web view, no web
//! content process.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSData, NSError, NSHTTPCookie, NSHTTPURLResponse, NSMutableURLRequest, NSString, NSURL,
    NSURLResponse, NSURLSession, NSURLSessionConfiguration,
};
use objc2_web_kit::WKWebsiteDataStore;

type Done = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

thread_local! {
    static PENDING: RefCell<HashMap<u64, Done>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

/// The largest document fetched (a runaway download must not fill memory).
pub const MAX_BYTES: usize = 512 * 1024 * 1024;

/// The user agent a tab's pages send: WebKit's own macOS string plus the Safari part Onyx adds
/// (`safari_ua_suffix`), so a server that checks it treats the PDF request as the page's.
pub fn document_user_agent() -> String {
    format!(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) {}",
        crate::view::safari_ua_suffix()
    )
}

/// Whether a cookie of `domain` and `path` goes with a request to `host` and `request_path`.
pub fn cookie_matches(
    domain: &str,
    path: &str,
    secure: bool,
    host: &str,
    request_path: &str,
    https: bool,
) -> bool {
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    let h = host.to_ascii_lowercase();
    let host_ok = h == d || h.ends_with(&format!(".{d}"));
    let path = if path.is_empty() { "/" } else { path };
    let path_ok = request_path.starts_with(path.trim_end_matches('/'));
    host_ok && path_ok && (https || !secure)
}

fn deliver(id: u64, result: Result<Vec<u8>, String>) {
    if let Some(done) = PENDING.with(|p| p.borrow_mut().remove(&id)) {
        done(result);
    }
}

/// Downloads `url` into memory. The cookies are those `store` holds for it. `ephemeral` uses a
/// session with no cache and no credentials kept (a private window). `done` runs on the main
/// thread with the bytes, or why it failed (also for a status other than 200 to 299).
pub fn fetch_document(store: &WKWebsiteDataStore, url: &url::Url, ephemeral: bool, done: Done) {
    let id = NEXT.with(|n| n.replace(n.get() + 1));
    PENDING.with(|p| p.borrow_mut().insert(id, done));
    let url = url.clone();
    let list = RefCell::new(Some(()));
    let block = RcBlock::new(
        move |cookies: NonNull<objc2_foundation::NSArray<NSHTTPCookie>>| {
            if list.borrow_mut().take().is_none() {
                return;
            }
            // SAFETY: WebKit passes a valid array for the duration of the call.
            let cookies: Vec<Retained<NSHTTPCookie>> = unsafe { cookies.as_ref() }.iter().collect();
            start(id, &url, ephemeral, &cookies);
        },
    );
    // SAFETY: main thread; the block is retained by WebKit until it runs.
    unsafe { store.httpCookieStore().getAllCookies(&block) };
}

fn start(id: u64, url: &url::Url, ephemeral: bool, cookies: &[Retained<NSHTTPCookie>]) {
    let (Some(host), Some(ns)) = (
        url.host_str(),
        NSURL::URLWithString(&NSString::from_str(url.as_str())),
    ) else {
        return deliver(id, Err("This address can't be opened.".into()));
    };
    let header: Vec<String> = cookies
        .iter()
        .filter(|c| {
            cookie_matches(
                &c.domain().to_string(),
                &c.path().to_string(),
                c.isSecure(),
                host,
                url.path(),
                url.scheme() == "https",
            )
        })
        .map(|c| format!("{}={}", c.name(), c.value()))
        .collect();
    let request = NSMutableURLRequest::requestWithURL(&ns);
    request.setValue_forHTTPHeaderField(
        Some(&NSString::from_str(&document_user_agent())),
        &NSString::from_str("User-Agent"),
    );
    if !header.is_empty() {
        request.setValue_forHTTPHeaderField(
            Some(&NSString::from_str(&header.join("; "))),
            &NSString::from_str("Cookie"),
        );
    }
    let config = if ephemeral {
        NSURLSessionConfiguration::ephemeralSessionConfiguration()
    } else {
        NSURLSessionConfiguration::defaultSessionConfiguration()
    };
    config.setHTTPShouldSetCookies(false);
    config.setTimeoutIntervalForRequest(60.0);
    let session = NSURLSession::sessionWithConfiguration(&config);
    let finished = RcBlock::new(
        move |data: *mut NSData, response: *mut NSURLResponse, error: *mut NSError| {
            // SAFETY: URLSession passes live objects or null, on its own queue; nothing outlives
            // the call (the bytes are copied).
            let result = unsafe {
                if let Some(e) = error.as_ref() {
                    Err(e.localizedDescription().to_string())
                } else if let Some(r) = response
                    .as_ref()
                    .and_then(|r| (r as &AnyObject).downcast_ref::<NSHTTPURLResponse>())
                    .filter(|r| !(200..300).contains(&r.statusCode()))
                {
                    Err(format!("The server answered {}.", r.statusCode()))
                } else {
                    match data.as_ref() {
                        Some(d) if d.len() <= MAX_BYTES => Ok(d.to_vec()),
                        Some(_) => Err("This document is too large to open here.".into()),
                        None => Err("The server sent nothing.".into()),
                    }
                }
            };
            DispatchQueue::main().exec_async(move || deliver(id, result));
        },
    );
    // SAFETY: the block is retained by the session until the task ends; the task is started once.
    unsafe {
        session
            .dataTaskWithRequest_completionHandler(&request, &finished)
            .resume()
    };
}

#[cfg(test)]
mod tests {
    use super::cookie_matches as m;

    #[test]
    fn the_request_says_it_is_the_pages_browser() {
        let ua = super::document_user_agent();
        assert!(ua.starts_with("Mozilla/5.0 (Macintosh;") && ua.contains("AppleWebKit/605.1.15"));
        assert!(
            ua.contains(" Version/") && ua.ends_with("Safari/605.1.15"),
            "{ua}"
        );
    }

    #[test]
    fn a_cookie_goes_with_its_domain_path_and_scheme() {
        assert!(m(
            ".example.com",
            "/",
            false,
            "www.example.com",
            "/a.pdf",
            true
        ));
        assert!(m(
            "example.com",
            "/docs",
            false,
            "example.com",
            "/docs/a.pdf",
            false
        ));
        assert!(!m(
            "example.com",
            "/docs",
            false,
            "example.com",
            "/other/a.pdf",
            true
        ));
        assert!(!m("example.com", "/", false, "badexample.com", "/", true));
        assert!(
            !m("example.com", "/", true, "example.com", "/", false),
            "secure cookies stay on https"
        );
    }
}
