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

pub type Shared = Rc<RefCell<HttpsFirst>>;

pub struct HttpsHost {
    pub inner: Option<Rc<dyn PageHost>>,
    pub state: Shared,
    /// Shows "This page isn't encrypted. Continue?" for the URL.
    pub warn: Rc<dyn Fn(&Url)>,
}

impl PageHost for HttpsHost {
    fn decide_navigation(&self, req: &NavRequest) -> NavDecision {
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

    fn exempt_from_blocking(&self, url: &Url) -> bool {
        self.inner.as_ref().is_some_and(|h| h.exempt_from_blocking(url))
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

/// An upgraded load failed: retries the original http URL once, through `load`. True when it
/// did (the failure is not the user's to see yet).
pub fn fallback_on_failure(state: &Shared, failed: &Url, load: &mut dyn FnMut(&Url)) -> bool {
    let retry = state.borrow_mut().take_fallback(failed);
    retry.map(|url| load(&url)).is_some()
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
    fn plain_http_links_are_upgraded_but_typed_ones_are_not() {
        let (h, _) = host(None, false);
        assert_eq!(
            h.decide_navigation(&req("http://example.com/a", NavKind::LinkClicked, true)),
            NavDecision::Load(u("https://example.com/a"))
        );
        assert_eq!(h.decide_navigation(&req("http://example.com/a", NavKind::Other, true)), NavDecision::Allow);
    }

    #[test]
    fn typed_http_warns_when_enabled() {
        let (h, warned) = host(None, true);
        assert_eq!(h.decide_navigation(&req("http://example.com/", NavKind::Other, true)), NavDecision::Cancel);
        assert_eq!(warned.get(), 1);
    }

    #[test]
    fn upgrade_failure_retries_http_once() {
        let (h, _) = host(None, false);
        let NavDecision::Load(https) = h.decide_navigation(&req("http://example.com/", NavKind::LinkClicked, true)) else {
            panic!()
        };
        let loads = RefCell::new(Vec::new());
        for _ in 0..2 {
            fallback_on_failure(&h.state, &https, &mut |u| loads.borrow_mut().push(u.to_string()));
        }
        assert_eq!(*loads.borrow(), ["http://example.com/"]);
        // And the retry itself is not upgraded again.
        assert_eq!(h.decide_navigation(&req("http://example.com/", NavKind::Other, true)), NavDecision::Allow);
    }

    #[test]
    fn warn_banner_text() {
        assert_eq!(WARN_TITLE, "This page isn't encrypted.");
        assert_eq!(WARN_BUTTONS, ["Go back", "Continue"]);
    }
}
