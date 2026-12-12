//! Navigation policy: the host's decision, rule lists on or off per navigation, the cosmetic
//! script, and which responses become downloads.

use std::ptr::NonNull;
use std::rc::Rc;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::{MainThreadOnly, Message};
use objc2_foundation::{NSHTTPURLResponse, NSString, NSURL, NSURLRequest};
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationResponse, WKNavigationResponsePolicy,
    WKNavigationType, WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebpagePreferences,
};
use onyx_engine::{NavDecision, NavKind, NavRequest, PageEvent, PageHost};

use crate::blocking::COSMETIC_MARKER;
use crate::delegate::{NavigationDelegate, to_url};
use crate::private;

type ActionHandler = RcBlock<dyn Fn(WKNavigationActionPolicy, NonNull<WKWebpagePreferences>)>;

/// WebKit aborts the app if a navigation's decision handler is dropped without being called.
/// This answers "allow" exactly once: when asked, or when dropped unanswered (for example, a
/// host that discards its cosmetic-script callback because the tab went to sleep).
struct AllowOnce {
    handler: Option<ActionHandler>,
    prefs: Retained<WKWebpagePreferences>,
    download: bool,
}

impl AllowOnce {
    fn allow(mut self) {
        if let Some(h) = self.handler.take() {
            allow(&h, &self.prefs, self.download);
        }
    }
}

impl Drop for AllowOnce {
    fn drop(&mut self) {
        if let Some(h) = self.handler.take() {
            allow(&h, &self.prefs, self.download);
        }
    }
}

/// Allows the navigation, or turns it into a download (`<a download>`).
fn allow(handler: &ActionHandler, prefs: &WKWebpagePreferences, download: bool) {
    let policy = if download {
        WKNavigationActionPolicy::Download
    } else {
        WKNavigationActionPolicy::Allow
    };
    handler.call((policy, NonNull::from(prefs)));
}

pub(crate) fn action(
    delegate: &NavigationDelegate,
    web_view: &WKWebView,
    action: &WKNavigationAction,
    prefs: &WKWebpagePreferences,
    handler: &DynBlock<dyn Fn(WKNavigationActionPolicy, NonNull<WKWebpagePreferences>)>,
) {
    let handler = handler.copy();
    if crate::link_router::route(web_view, action) {
        return handler.call((WKNavigationActionPolicy::Cancel, NonNull::from(prefs)));
    }
    // SAFETY: property getters on a live navigation action, on the main thread.
    let (main_frame, url, download) = unsafe {
        (
            action.targetFrame().is_some_and(|f| f.isMainFrame()),
            action.request().URL().and_then(|u| to_url(&u)),
            action.shouldPerformDownload(),
        )
    };
    // Links for other apps: WebKit would drop them silently, so macOS gets them instead.
    if let Some(u) = url
        .as_ref()
        .filter(|u| onyx_engine::is_external_scheme(u.scheme()))
    {
        // SAFETY: a property getter on a live navigation action, on the main thread.
        let clicked = unsafe { action.navigationType() } == WKNavigationType::LinkActivated;
        delegate.emit(PageEvent::OpenExternal {
            url: u.clone(),
            clicked,
        });
        return handler.call((WKNavigationActionPolicy::Cancel, NonNull::from(prefs)));
    }
    if main_frame {
        // SAFETY: property getters on a live navigation action, on the main thread.
        let post = unsafe { action.request().HTTPMethod() }
            .is_some_and(|m| !m.to_string().eq_ignore_ascii_case("GET"));
        delegate.loaded_by_post().set(post);
    }
    let (Some(host), Some(url), true) = (delegate.host(), url, main_frame) else {
        return allow(&handler, prefs, download);
    };
    let job = Job {
        delegate: delegate.retain(),
        web_view: web_view.retain(),
        action: action.retain(),
        prefs: prefs.retain(),
        handler,
        host,
        url,
        download,
    };
    // The first page never loads unblocked: its navigation waits for the rule lists.
    match delegate.rule_lists() {
        Some(lists) => lists.when_ready(Box::new(move || job.decide())),
        None => job.decide(),
    }
}

struct Job {
    delegate: Retained<NavigationDelegate>,
    web_view: Retained<WKWebView>,
    action: Retained<WKNavigationAction>,
    prefs: Retained<WKWebpagePreferences>,
    handler: ActionHandler,
    host: Rc<dyn PageHost>,
    url: url::Url,
    /// The page marked the link `download`: an allowed navigation becomes a download.
    download: bool,
}

impl Job {
    fn decide(self) {
        // SAFETY: property getters on live objects, on the main thread.
        let (kind, source) = unsafe {
            (
                nav_kind(self.action.navigationType()),
                self.web_view.URL().and_then(|u| to_url(&u)),
            )
        };
        let req = NavRequest {
            url: self.url.clone(),
            source,
            main_frame: true,
            kind,
        };
        match self.host.decide_navigation(&req) {
            NavDecision::Cancel => self.handler.call((
                WKNavigationActionPolicy::Cancel,
                NonNull::from(&*self.prefs),
            )),
            NavDecision::Load(to) => {
                self.handler.call((
                    WKNavigationActionPolicy::Cancel,
                    NonNull::from(&*self.prefs),
                ));
                if let Some(u) = NSURL::URLWithString(&NSString::from_str(to.as_str())) {
                    // SAFETY: loadRequest on the main thread with a valid request.
                    unsafe { self.web_view.loadRequest(&NSURLRequest::requestWithURL(&u)) };
                }
            }
            NavDecision::Allow => self.allow(),
        }
    }

    fn allow(self) {
        let exempt = self.host.exempt_from_blocking(&self.url);
        // SAFETY: property getters on a live web view, on the main thread.
        let controller = unsafe { self.web_view.configuration().userContentController() };
        if let Some(lists) = self.delegate.rule_lists() {
            lists.apply(&controller, exempt);
        }
        private::set_autoplay_policy(&self.prefs, self.host.autoplay(&self.url));
        // SAFETY: a public property setter (macOS 13+) on this navigation's preferences, main thread.
        unsafe {
            self.prefs
                .setLockdownModeEnabled(self.host.lighter(&self.url));
        };
        crate::caps::auth::apply_fingerprint(&self.delegate, &self.prefs);
        if exempt || !matches!(self.url.scheme(), "http" | "https") {
            replace_config_script(&controller, None);
            return allow(&self.handler, &self.prefs, self.download);
        }
        let once = AllowOnce {
            handler: Some(self.handler),
            prefs: self.prefs,
            download: self.download,
        };
        self.host.cosmetic_script(
            &self.url,
            Box::new(move |script| {
                replace_config_script(&controller, script.as_deref());
                once.allow();
            }),
        );
    }
}

fn nav_kind(t: WKNavigationType) -> NavKind {
    match t {
        WKNavigationType::LinkActivated => NavKind::LinkClicked,
        WKNavigationType::Reload => NavKind::Reload,
        WKNavigationType::BackForward => NavKind::BackForward,
        WKNavigationType::FormSubmitted | WKNavigationType::FormResubmitted => NavKind::FormSubmit,
        _ => NavKind::Other,
    }
}

/// Swaps Onyx's own cosmetic script (found by its marker) and keeps every other user script.
fn replace_config_script(controller: &WKUserContentController, script: Option<&str>) {
    // SAFETY: content controller reads and writes on the main thread.
    unsafe {
        let all = controller.userScripts();
        let keep: Vec<Retained<WKUserScript>> = all
            .iter()
            .filter(|s| !s.source().to_string().starts_with(COSMETIC_MARKER))
            .collect();
        if script.is_none() && keep.len() == all.count() {
            return;
        }
        controller.removeAllUserScripts();
        for s in &keep {
            controller.addUserScript(s);
        }
        if let Some(src) = script {
            let s = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(controller.mtm()),
                &NSString::from_str(src),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
            );
            controller.addUserScript(&s);
        }
    }
}

pub(crate) fn response(
    delegate: &NavigationDelegate,
    response: &WKNavigationResponse,
    handler: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
) {
    // SAFETY: property getters on a live navigation response, on the main thread.
    let (resp, can_show) = unsafe { (response.response(), response.canShowMIMEType()) };
    let http = resp.downcast_ref::<NSHTTPURLResponse>();
    let header = |name: &str| {
        http.and_then(|h| h.valueForHTTPHeaderField(&NSString::from_str(name)))
            .map(|v| v.to_string())
    };
    let url = resp.URL().and_then(|u| to_url(&u));
    // A header over plain HTTP could be injected by anyone on the path; only HTTPS counts.
    if let (Some(host), Some(url), Some(hsts)) =
        (delegate.host(), url, header("Strict-Transport-Security"))
        && url.scheme() == "https"
        && let Some(h) = url.host_str()
    {
        host.note_hsts(h, &hsts);
    }
    let attachment = header("Content-Disposition").is_some_and(|d| {
        d.trim_start()
            .to_ascii_lowercase()
            .starts_with("attachment")
    });
    // A PDF in the main frame goes to the host's own viewer: no web content process holds it.
    if !attachment
        && delegate.pdf_handoff().get()
        // SAFETY: property getter on a live navigation response, on the main thread.
        && unsafe { response.isForMainFrame() }
        && resp
            .MIMEType()
            .is_some_and(|m| m.to_string().eq_ignore_ascii_case("application/pdf"))
        && let Some(url) = resp.URL().and_then(|u| to_url(&u))
        && matches!(url.scheme(), "http" | "https" | "file")
    {
        handler.call((WKNavigationResponsePolicy::Cancel,));
        delegate.emit(onyx_engine::PageEvent::OpenPdf { url });
        return;
    }
    // A Word document link in the main frame goes to the host. One the site sends as a download
    // (Content-Disposition: attachment: Google Docs' and Drive's exports, mail attachments, any
    // Download button) stays a download: the person asked to save it, and a viewer can't fetch
    // an address only their login can open.
    if delegate.word_handoff().get()
        && !attachment
        // SAFETY: property getter on a live navigation response, on the main thread.
        && unsafe { response.isForMainFrame() }
        && let Some(url) = resp.URL().and_then(|u| to_url(&u))
        && is_word_response(resp.MIMEType().map(|m| m.to_string()).as_deref(), &url)
    {
        handler.call((WKNavigationResponsePolicy::Cancel,));
        delegate.emit(onyx_engine::PageEvent::OpenWord { url });
        return;
    }
    handler.call((if !can_show || attachment {
        WKNavigationResponsePolicy::Download
    } else {
        WKNavigationResponsePolicy::Allow
    },));
}

/// Whether a response is a Word document: its MIME type, or a `.docx`/`.doc` path. http(s) only.
pub(crate) fn is_word_response(mime: Option<&str>, url: &url::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let mime_word = mime.is_some_and(|m| {
        let m = m.split(';').next().unwrap_or("").trim();
        m.eq_ignore_ascii_case(
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ) || m.eq_ignore_ascii_case("application/msword")
    });
    let path = url.path().to_ascii_lowercase();
    mime_word || path.ends_with(".docx") || path.ends_with(".doc")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_responses_are_found() {
        let u = |s: &str| url::Url::parse(s).unwrap();
        let docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
        assert!(is_word_response(Some(docx), &u("https://a.test/get?id=1")));
        assert!(is_word_response(
            Some("application/msword; x=y"),
            &u("http://a.test/x")
        ));
        assert!(is_word_response(None, &u("https://a.test/dir/Report.DOCX")));
        assert!(is_word_response(
            Some("application/octet-stream"),
            &u("https://a.test/a.doc")
        ));
        assert!(!is_word_response(
            Some("text/html"),
            &u("https://a.test/page")
        ));
        assert!(!is_word_response(
            Some("application/pdf"),
            &u("https://a.test/a.pdf")
        ));
        assert!(!is_word_response(Some(docx), &u("file:///tmp/a.docx")));
        assert!(!is_word_response(None, &u("https://a.test/a.docx.html")));
    }

    #[test]
    fn navigation_types_map_to_kinds() {
        assert_eq!(
            nav_kind(WKNavigationType::LinkActivated),
            NavKind::LinkClicked
        );
        assert_eq!(nav_kind(WKNavigationType::Reload), NavKind::Reload);
        assert_eq!(
            nav_kind(WKNavigationType::BackForward),
            NavKind::BackForward
        );
        assert_eq!(
            nav_kind(WKNavigationType::FormResubmitted),
            NavKind::FormSubmit
        );
        assert_eq!(nav_kind(WKNavigationType::Other), NavKind::Other);
    }
}
