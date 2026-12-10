//! HTTPS first and fingerprinting protection.
//!
//! [`HttpsHost`] wraps the page's existing host (the security feature's) and delegates every
//! decision to it first. Only a navigation the inner host allows can be upgraded, so the ad
//! blocker's and the tracking-parameter strip's answers are never overridden.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use onyx_engine::{
    Autoplay, DownloadAnswer, DownloadRequest, FilePick, JsDialog, MediaRequest, NavDecision, NavKind, NavRequest, PageHost,
};
use onyx_privacy::https::{Decision, HttpsFirst};
use url::Url;

pub const WARN_TITLE: &str = "This page isn't encrypted.";
pub const WARN_DETAIL: &str = "Anything you send or read on it can be seen by others on the network. Continue?";
pub const WARN_BUTTONS: [&str; 2] = ["Go back", "Continue"];

pub const FALLBACK_TITLE: &str = "This site doesn't support a secure connection.";
pub const FALLBACK_BUTTONS: [&str; 2] = ["Go back", "Continue over http"];

/// What the interstitial says after the https try for `host` failed.
pub fn fallback_detail(host: &str) -> String {
    format!(
        "Onyx tried a secure connection to {host} first and it didn't load. If you continue, \
         anything you send or read on it can be seen by others on the network."
    )
}

pub type Shared = Rc<RefCell<HttpsFirst>>;

pub struct HttpsHost {
    pub inner: Option<Rc<dyn PageHost>>,
    pub state: Shared,
    /// Shows "This page isn't encrypted. Continue?" for the URL.
    pub warn: Rc<dyn Fn(&Url)>,
    /// Gives the page the user agent of the site a main-frame navigation goes to.
    pub agent: Rc<dyn Fn(&Url)>,
}

impl HttpsHost {
    fn decide(&self, req: &NavRequest) -> NavDecision {
        let inner = self.inner.as_ref().map_or(NavDecision::Allow, |h| h.decide_navigation(req));
        // Going back to a page the user already has, or reloading it, is never rewritten.
        let history = matches!(req.kind, NavKind::BackForward | NavKind::Reload);
        if inner != NavDecision::Allow || !req.main_frame || history {
            return inner;
        }
        // A load the app itself makes (the address bar) carries the scheme the user typed.
        let typed = req.kind == NavKind::Other;
        match self.state.borrow_mut().decide(&req.url, typed, 0.0) {
            Decision::Keep => NavDecision::Allow,
            Decision::Upgrade(https) => NavDecision::Load(https),
            Decision::WarnHttp => {
                (self.warn)(&req.url);
                NavDecision::Cancel
            }
        }
    }
}

impl PageHost for HttpsHost {
    fn decide_navigation(&self, req: &NavRequest) -> NavDecision {
        let d = self.decide(req);
        // The site's user agent, only for a load that really happens in this tab.
        if req.main_frame {
            match &d {
                NavDecision::Allow => (self.agent)(&req.url),
                NavDecision::Load(to) => (self.agent)(to),
                NavDecision::Cancel => {}
            }
        }
        d
    }

    fn exempt_from_blocking(&self, url: &Url) -> bool {
        self.inner.as_ref().is_some_and(|h| h.exempt_from_blocking(url))
    }

    fn lighter(&self, url: &Url) -> bool {
        self.inner.as_ref().is_some_and(|h| h.lighter(url))
    }

    fn cosmetic_script(&self, url: &Url, reply: Box<dyn FnOnce(Option<String>)>) {
        match &self.inner {
            Some(h) => h.cosmetic_script(url, reply),
            None => reply(None),
        }
    }

    fn media_capture(&self, req: MediaRequest, reply: Box<dyn FnOnce(bool)>) {
        match &self.inner {
            Some(h) => h.media_capture(req, reply),
            None => reply(false),
        }
    }

    fn autoplay(&self, url: &Url) -> Autoplay {
        self.inner.as_ref().map_or(Autoplay::AllowAll, |h| h.autoplay(url))
    }

    fn cert_exception(&self, host: &str, port: u16) -> bool {
        self.inner.as_ref().is_some_and(|h| h.cert_exception(host, port))
    }

    fn note_hsts(&self, host: &str, header: &str) {
        if let Some(h) = &self.inner {
            h.note_hsts(host, header);
        }
    }

    fn download(&self, req: DownloadRequest, reply: Box<dyn FnOnce(DownloadAnswer)>) {
        match &self.inner {
            Some(h) => h.download(req, reply),
            None => reply(DownloadAnswer::Cancel),
        }
    }

    fn download_finished(&self, path: &Path, result: Result<(), String>) {
        if let Some(h) = &self.inner {
            h.download_finished(path, result);
        }
    }

    fn pick_files(&self, req: FilePick, reply: Box<dyn FnOnce(Option<Vec<PathBuf>>)>) {
        match &self.inner {
            Some(h) => h.pick_files(req, reply),
            None => reply(None),
        }
    }

    fn js_dialog(&self, req: JsDialog, reply: Box<dyn FnOnce(Option<String>)>) {
        match &self.inner {
            Some(h) => h.js_dialog(req, reply),
            None => reply(None),
        }
    }
}

/// Whether a failed https try says "this site does not do https" (a TLS failure, or nothing
/// listening on the secure port, or the secure port timing out, which is how a host that drops
/// port 443 fails), the only cases that may offer plain http. Offline and DNS errors say nothing
/// about the site's https, so they get the normal error page.
pub fn offers_http(domain: &str, code: i64) -> bool {
    // NSURLErrorSecureConnectionFailed, NSURLErrorCannotConnectToHost, NSURLErrorTimedOut.
    domain == "NSURLErrorDomain" && matches!(code, -1200 | -1004 | -1001)
}

/// An upgraded load failed: the original http URL, once, for the interstitial that asks the
/// person whether to continue over plain http. `None` when we did not upgrade it.
pub fn failed_upgrade(state: &Shared, failed: &Url) -> Option<Url> {
    state.borrow_mut().take_fallback(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }
    fn req(url: &str, kind: NavKind, main: bool) -> NavRequest {
        NavRequest { url: u(url), source: None, main_frame: main, kind }
    }

    struct Inner(NavDecision);
    impl PageHost for Inner {
        fn decide_navigation(&self, _: &NavRequest) -> NavDecision {
            self.0.clone()
        }
        fn autoplay(&self, _: &Url) -> Autoplay {
            Autoplay::Never
        }
        fn cert_exception(&self, _: &str, _: u16) -> bool {
            true
        }
    }

    fn host(inner: Option<NavDecision>, warn_http: bool) -> (HttpsHost, Rc<Cell<u32>>) {
        let warned = Rc::new(Cell::new(0));
        let w = warned.clone();
        let h = HttpsHost {
            inner: inner.map(|d| Rc::new(Inner(d)) as Rc<dyn PageHost>),
            state: Rc::new(RefCell::new(HttpsFirst::new(true, warn_http))),
            warn: Rc::new(move |_| w.set(w.get() + 1)),
            agent: Rc::new(|_| {}),
        };
        (h, warned)
    }

    #[test]
    fn https_decorator_delegates_other_decisions() {
        let (h, _) = host(Some(NavDecision::Allow), false);
        assert_eq!(h.autoplay(&u("https://a.test/")), Autoplay::Never);
        assert!(h.cert_exception("a.test", 443));
        // A blocked navigation stays blocked, and a rewrite by the inner host is kept as is.
        let target = u("http://elsewhere.example.com/");
        for inner in [NavDecision::Cancel, NavDecision::Load(target.clone())] {
            let (h, _) = host(Some(inner.clone()), false);
            assert_eq!(h.decide_navigation(&req("http://example.com/", NavKind::LinkClicked, true)), inner);
        }
        // Non-http navigations and subframes are untouched.
        assert_eq!(h.decide_navigation(&req("https://example.com/", NavKind::LinkClicked, true)), NavDecision::Allow);
        assert_eq!(h.decide_navigation(&req("http://example.com/", NavKind::LinkClicked, false)), NavDecision::Allow);
        assert_eq!(h.decide_navigation(&req("http://example.com/", NavKind::BackForward, true)), NavDecision::Allow);
    }

    #[test]
    fn plain_http_links_and_typed_addresses_are_upgraded() {
        let (h, _) = host(None, false);
        for kind in [NavKind::LinkClicked, NavKind::Other] {
            assert_eq!(
                h.decide_navigation(&req("http://example.com/a", kind, true)),
                NavDecision::Load(u("https://example.com/a"))
            );
        }
    }

    #[test]
    fn http_warns_after_a_failed_upgrade_when_enabled() {
        let (h, warned) = host(None, true);
        let NavDecision::Load(https) = h.decide_navigation(&req("http://example.com/", NavKind::Other, true)) else {
            panic!()
        };
        assert_eq!(warned.get(), 0);
        failed_upgrade(&h.state, &https);
        assert_eq!(h.decide_navigation(&req("http://example.com/", NavKind::Other, true)), NavDecision::Cancel);
        assert_eq!(warned.get(), 1);
    }

    #[test]
    fn only_tls_failures_offer_http() {
        assert!(offers_http("NSURLErrorDomain", -1200));
        assert!(offers_http("NSURLErrorDomain", -1004));
        // A host that drops port 443 times out.
        assert!(offers_http("NSURLErrorDomain", -1001));
        // Offline, DNS failure, lost connection.
        for code in [-1009, -1003, -1005] {
            assert!(!offers_http("NSURLErrorDomain", code), "{code}");
        }
        assert!(!offers_http("WebKitErrorDomain", -1200));
    }

    #[test]
    fn upgrade_failure_offers_http_once_and_the_choice_is_not_upgraded_again() {
        let (h, _) = host(None, false);
        let NavDecision::Load(https) = h.decide_navigation(&req("http://example.com/", NavKind::Other, true)) else {
            panic!()
        };
        assert_eq!(failed_upgrade(&h.state, &https), Some(u("http://example.com/")));
        assert_eq!(failed_upgrade(&h.state, &https), None);
        // Continuing over http is not upgraded again.
        assert_eq!(h.decide_navigation(&req("http://example.com/", NavKind::Other, true)), NavDecision::Allow);
    }

    #[test]
    fn warn_banner_text() {
        assert_eq!(WARN_TITLE, "This page isn't encrypted.");
        assert_eq!(WARN_BUTTONS, ["Go back", "Continue"]);
    }
}
