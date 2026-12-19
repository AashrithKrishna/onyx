//! Navigation delegate and KVO observer that turn WebKit callbacks into
//! `PageEvent`s.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSEventModifierFlags;
use objc2_foundation::{
    NSArray, NSError, NSString, NSURL, NSURLAuthenticationChallenge, NSURLCredential,
    NSURLErrorCancelled, NSURLErrorDomain, NSURLErrorFailingURLErrorKey,
    NSURLSessionAuthChallengeDisposition, ns_string,
};
use objc2_web_kit::{
    WKDownload, WKFrameInfo, WKMediaCaptureType, WKNavigation, WKNavigationAction,
    WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse,
    WKNavigationResponsePolicy, WKNavigationType, WKOpenPanelParameters, WKPermissionDecision,
    WKScriptMessage, WKScriptMessageHandler, WKSecurityOrigin, WKUIDelegate,
    WKUserContentController, WKWebView, WKWebViewConfiguration, WKWebpagePreferences,
    WKWindowFeatures,
};
use onyx_engine::{JsDialogKind, PageEvent, PageHost, ReadPassage};

use crate::blocking::RuleLists;
use crate::{challenge, download, policy, ui_delegate};

pub(crate) type Sink = Rc<dyn Fn(PageEvent)>;

/// Key paths observed on the web view.
pub(crate) const OBSERVED_KEYS: [&str; 4] = ["URL", "title", "canGoBack", "canGoForward"];

#[derive(Default)]
pub(crate) struct Ivars {
    sink: RefCell<Option<Sink>>,
    host: RefCell<Option<Rc<dyn PageHost>>>,
    rule_lists: RefCell<Option<Rc<RuleLists>>>,
    /// The URL whose certificate was last refused, for `reload_after_exception`.
    cert_failed: RefCell<Option<url::Url>>,
    /// Who answers basic-auth challenges (none: WebKit's default handling).
    auth_host: RefCell<Option<Rc<dyn onyx_engine::caps::AuthHost>>>,
    /// Network-integrity ("fingerprinting") protection for navigations of this page.
    fingerprint: Cell<bool>,
    /// The next main-frame navigation runs without it (the menu's one-shot reload).
    fingerprint_skip_once: Cell<bool>,
    /// The error domain and code of the last failed load, for `WebKitPage::last_load_error`.
    last_error: RefCell<Option<(String, i64)>>,
    /// When the web content process last died.
    crashed_at: Cell<Option<std::time::Instant>>,
    /// When the last link click with Option held happened (a download it starts flips routing).
    option_click: Cell<Option<std::time::Instant>>,
    /// Main-frame PDFs are handed to the host (`PageEvent::OpenPdf`) instead of shown here.
    pdf_handoff: Cell<bool>,
    /// Main-frame Word documents are handed to the host (`PageEvent::OpenWord`).
    word_handoff: Cell<bool>,
    /// Swipe back to the opener tab, for a page with no history of its own.
    opener_swipe: RefCell<Option<Rc<crate::gestures::OpenerSwipe>>>,
    /// Navigation gestures begun so far (the snapshot clean-up waits for the newest).
    gesture_count: Cell<u64>,
    /// `window.open` and `target=_blank` make a real page for the host (`PageEvent::PopupOpened`).
    real_popups: Cell<bool>,
    /// The last main-frame navigation was a POST (a reload would send the form again).
    loaded_by_post: Cell<bool>,
    /// JavaScript dialogs the host has not answered yet.
    dialogs_open: Cell<u32>,
}

/// A second crash within this long of the first is not retried.
const CRASH_LOOP: std::time::Duration = std::time::Duration::from_secs(60);

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxNavigationDelegate"]
    #[ivars = Ivars]
    pub(crate) struct NavigationDelegate;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for NavigationDelegate {}

    // SAFETY: the method signatures match the WKNavigationDelegate protocol.
    unsafe impl WKNavigationDelegate for NavigationDelegate {
        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn did_start(&self, _web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.emit(PageEvent::LoadStarted);
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, _web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.emit(PageEvent::LoadFinished);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(&self, web_view: &WKWebView, _navigation: Option<&WKNavigation>, error: &NSError) {
            self.fail(web_view, error);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(
            &self,
            web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.fail(web_view, error);
        }

        #[unsafe(method(webView:decidePolicyForNavigationAction:preferences:decisionHandler:))]
        fn decide_action(
            &self,
            web_view: &WKWebView,
            action: &WKNavigationAction,
            prefs: &WKWebpagePreferences,
            handler: &DynBlock<dyn Fn(WKNavigationActionPolicy, NonNull<WKWebpagePreferences>)>,
        ) {
            // SAFETY: property getters on a live navigation action, on the main thread.
            let (kind, flags) = unsafe { (action.navigationType(), action.modifierFlags()) };
            if kind == WKNavigationType::LinkActivated {
                self.ivars().option_click.set(
                    flags
                        .contains(NSEventModifierFlags::Option)
                        .then(std::time::Instant::now),
                );
            }
            policy::action(self, web_view, action, prefs, handler);
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _web_view: &WKWebView,
            response: &WKNavigationResponse,
            handler: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            policy::response(self, response, handler);
        }

        #[unsafe(method(webView:didReceiveAuthenticationChallenge:completionHandler:))]
        fn challenge(
            &self,
            _web_view: &WKWebView,
            challenge: &NSURLAuthenticationChallenge,
            handler: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>,
        ) {
            challenge::handle(self, challenge, handler);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn process_terminated(&self, web_view: &WKWebView) {
            self.content_process_gone(web_view);
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_download(&self, _web_view: &WKWebView, action: &WKNavigationAction, d: &WKDownload) {
            // SAFETY: a property getter on a live navigation action, on the main thread.
            let option = unsafe { action.modifierFlags() }.contains(NSEventModifierFlags::Option);
            self.ivars().option_click.take();
            download::attach(self, d, option);
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_download(&self, _web_view: &WKWebView, _r: &WKNavigationResponse, d: &WKDownload) {
            // The link click that led here, if it was recent (a response can't carry modifiers).
            let option = self
                .ivars()
                .option_click
                .take()
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(30));
            download::attach(self, d, option);
        }
    }

    // SAFETY: the method signature matches WKScriptMessageHandler.
    unsafe impl WKScriptMessageHandler for NavigationDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            // Frames inside the page can call the handler too; only the page itself speaks.
            // SAFETY: property getters on a message delivered on the main thread.
            if !unsafe { message.frameInfo().isMainFrame() } {
                return;
            }
            // SAFETY: as above.
            let body = unsafe { message.body() };
            let Ok(text) = body.downcast::<NSString>() else { return };
            // Reads come only from the reading tracker's own world; a page cannot reach that handler.
            // SAFETY: property getter on a message delivered on the main thread.
            if unsafe { message.name() }.to_string() == crate::script::READ_HANDLER {
                if let Some(event) = read_event(&text.to_string()) {
                    self.emit(event);
                }
                return;
            }
            if let Some(target) = file_link(&text.to_string()) {
                // Only the main frame of a page that is itself a local file, judged by the frame
                // that sent the message (the web view's URL changes as soon as a load starts).
                // SAFETY: property getters on a message delivered on the main thread.
                let (web_view, frame) = unsafe { (message.webView(), message.frameInfo()) };
                // SAFETY: property getters on live frame info, on the main thread.
                let local = unsafe {
                    frame.isMainFrame() && frame.securityOrigin().protocol().to_string() == "file"
                };
                if let (true, Some(w)) = (local, web_view) {
                    crate::view::load_file_url(&w, &target);
                }
                return;
            }
            if let Some(event) = script_event(&text.to_string()) {
                self.emit(event);
            }
        }
    }

    // SAFETY: the method signature matches the WKUIDelegate protocol.
    unsafe impl WKUIDelegate for NavigationDelegate {
        /// Links with `target=_blank` and `window.open`. With real popups on, a real web view
        /// made from `configuration` goes back to WebKit (it loads the request itself, and the
        /// page keeps `window.opener`); the host shows it as a tab or a small window. Otherwise
        /// the host opens the URL and no web view is returned.
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            web_view: &WKWebView,
            configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            features: &WKWindowFeatures,
        ) -> *mut WKWebView {
            if crate::menu::take_pending(web_view, action) {
                return std::ptr::null_mut();
            }
            // SAFETY: property getters on a live navigation action, on the main thread.
            let url = unsafe { action.request().URL() }.and_then(|u| to_url(&u));
            if let Some(url) = &url
                && onyx_engine::is_external_scheme(url.scheme())
            {
                // `target=_blank` on a `mailto:` link and the like: another app opens it.
                // SAFETY: a property getter on a live navigation action, on the main thread.
                let clicked = unsafe { action.navigationType() } == WKNavigationType::LinkActivated;
                self.emit(PageEvent::OpenExternal {
                    url: url.clone(),
                    clicked,
                });
                return std::ptr::null_mut();
            }
            if !self.ivars().real_popups.get() {
                if let Some(url) = url {
                    self.emit(PageEvent::OpenRequested { url });
                }
                return std::ptr::null_mut();
            }
            let page = Rc::new(crate::view::WebKitPage::adopt(self.mtm(), configuration, self));
            let view = objc2::Message::retain(page.web_view());
            let token = crate::popup::stash(page, popup_size(features));
            self.emit(PageEvent::PopupOpened { token });
            // Nobody took it: drop it (the page's `window.open` gets null).
            if crate::popup::take_popup(token).is_some() {
                return std::ptr::null_mut();
            }
            // WebKit expects an autoreleased view, as from any delegate method.
            Retained::autorelease_ptr(view)
        }

        /// `window.close()`: the host closes the tab or window.
        #[unsafe(method(webViewDidClose:))]
        fn did_close(&self, _web_view: &WKWebView) {
            self.emit(PageEvent::CloseRequested);
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn open_panel(
            &self,
            _web_view: &WKWebView,
            params: &WKOpenPanelParameters,
            _frame: &WKFrameInfo,
            handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            ui_delegate::open_panel(self, params, handler);
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_alert(
            &self,
            _web_view: &WKWebView,
            message: &NSString,
            frame: &WKFrameInfo,
            handler: &DynBlock<dyn Fn()>,
        ) {
            let handler = handler.copy();
            ui_delegate::js_dialog(self, frame, message, JsDialogKind::Alert, move |_| {
                handler.call(())
            });
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_confirm(
            &self,
            _web_view: &WKWebView,
            message: &NSString,
            frame: &WKFrameInfo,
            handler: &DynBlock<dyn Fn(Bool)>,
        ) {
            let handler = handler.copy();
            ui_delegate::js_dialog(self, frame, message, JsDialogKind::Confirm, move |a| {
                handler.call((Bool::new(a.is_some()),))
            });
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn js_prompt(
            &self,
            _web_view: &WKWebView,
            prompt: &NSString,
            default_text: Option<&NSString>,
            frame: &WKFrameInfo,
            handler: &DynBlock<dyn Fn(*mut NSString)>,
        ) {
            let handler = handler.copy();
            let kind = JsDialogKind::Prompt {
                default: default_text.map(|t| t.to_string()).unwrap_or_default(),
            };
            ui_delegate::js_dialog(self, frame, prompt, kind, move |a| {
                let text = a.map(|t| NSString::from_str(&t));
                handler.call((text.as_ref().map_or(std::ptr::null_mut(), |t| {
                    Retained::as_ptr(t).cast_mut()
                }),))
            });
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn media_capture(
            &self,
            web_view: &WKWebView,
            origin: &WKSecurityOrigin,
            frame: &WKFrameInfo,
            kind: WKMediaCaptureType,
            handler: &DynBlock<dyn Fn(WKPermissionDecision)>,
        ) {
            ui_delegate::media_capture(self, web_view, origin, frame, kind, handler);
        }
    }

    impl NavigationDelegate {
        // SAFETY: matches -[NSObject observeValueForKeyPath:ofObject:change:context:].
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            key_path: Option<&NSString>,
            object: Option<&AnyObject>,
            _change: Option<&AnyObject>,
            _context: *mut c_void,
        ) {
            let (Some(key), Some(view)) = (key_path, object.and_then(|o| o.downcast_ref::<WKWebView>()))
            else {
                return;
            };
            // SAFETY: plain property getters on a live WKWebView, on the main
            // thread (this class is MainThreadOnly).
            let event = unsafe {
                match key.to_string().as_str() {
                    "URL" => view.URL().and_then(|u| to_url(&u)).map(PageEvent::UrlChanged),
                    "title" => Some(PageEvent::TitleChanged(
                        view.title().map(|t| t.to_string()).unwrap_or_default(),
                    )),
                    "canGoBack" => Some(PageEvent::CanGoBackChanged(view.canGoBack())),
                    "canGoForward" => Some(PageEvent::CanGoForwardChanged(view.canGoForward())),
                    _ => None,
                }
            };
            if let Some(event) = event {
                self.emit(event);
            }
        }
    }
);

impl NavigationDelegate {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        crate::private::install_gesture_callbacks(Self::class());
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    pub(crate) fn set_sink(&self, sink: Sink) {
        *self.ivars().sink.borrow_mut() = Some(sink);
    }

    pub(crate) fn set_host(&self, host: Rc<dyn PageHost>) {
        *self.ivars().host.borrow_mut() = Some(host);
    }

    pub(crate) fn host(&self) -> Option<Rc<dyn PageHost>> {
        self.ivars().host.borrow().clone()
    }

    pub(crate) fn set_rule_lists(&self, lists: Rc<RuleLists>) {
        *self.ivars().rule_lists.borrow_mut() = Some(lists);
    }

    pub(crate) fn rule_lists(&self) -> Option<Rc<RuleLists>> {
        self.ivars().rule_lists.borrow().clone()
    }

    pub(crate) fn set_auth_host(&self, host: Rc<dyn onyx_engine::caps::AuthHost>) {
        *self.ivars().auth_host.borrow_mut() = Some(host);
    }

    pub(crate) fn auth_host(&self) -> Option<Rc<dyn onyx_engine::caps::AuthHost>> {
        self.ivars().auth_host.borrow().clone()
    }

    pub(crate) fn fingerprint(&self) -> &Cell<bool> {
        &self.ivars().fingerprint
    }

    pub(crate) fn fingerprint_skip_once(&self) -> &Cell<bool> {
        &self.ivars().fingerprint_skip_once
    }

    pub(crate) fn last_error(&self) -> Option<(String, i64)> {
        self.ivars().last_error.borrow().clone()
    }

    pub(crate) fn loaded_by_post(&self) -> &Cell<bool> {
        &self.ivars().loaded_by_post
    }

    pub(crate) fn dialogs_open(&self) -> &Cell<u32> {
        &self.ivars().dialogs_open
    }

    pub(crate) fn pdf_handoff(&self) -> &Cell<bool> {
        &self.ivars().pdf_handoff
    }

    pub(crate) fn word_handoff(&self) -> &Cell<bool> {
        &self.ivars().word_handoff
    }

    pub(crate) fn set_opener_swipe(&self, s: Rc<crate::gestures::OpenerSwipe>) {
        *self.ivars().opener_swipe.borrow_mut() = Some(s);
    }

    pub(crate) fn opener_swipe(&self) -> Option<Rc<crate::gestures::OpenerSwipe>> {
        self.ivars().opener_swipe.borrow().clone()
    }

    pub(crate) fn real_popups(&self) -> &Cell<bool> {
        &self.ivars().real_popups
    }

    pub(crate) fn gesture_count(&self) -> &Cell<u64> {
        &self.ivars().gesture_count
    }

    pub(crate) fn take_cert_failed(&self) -> Option<url::Url> {
        self.ivars().cert_failed.borrow_mut().take()
    }

    pub(crate) fn emit(&self, event: PageEvent) {
        // Clone out first so the sink may call back into the page.
        let sink = self.ivars().sink.borrow().clone();
        if let Some(sink) = sink {
            sink(event);
        }
    }

    /// The web content process died and left the page blank. Reload it once; a page that kills
    /// its process again within a minute is reported as failed instead of looping.
    fn content_process_gone(&self, web_view: &WKWebView) {
        let now = std::time::Instant::now();
        let again = self
            .ivars()
            .crashed_at
            .replace(Some(now))
            .is_some_and(|t| now.duration_since(t) < CRASH_LOOP);
        if again {
            // SAFETY: property getter on a live WKWebView on the main thread.
            let url = unsafe { web_view.URL() }.and_then(|u| to_url(&u));
            let reason = "This page stopped responding.".to_string();
            return self.emit(PageEvent::LoadFailed { url, reason });
        }
        // SAFETY: reload on the main thread; the web view keeps its last URL after a crash.
        unsafe { web_view.reload() };
    }

    fn fail(&self, web_view: &WKWebView, error: &NSError) {
        // A navigation superseded by another one is not a failure the user should see.
        // SAFETY: NSURLErrorDomain is an immutable extern static.
        if error.code() == NSURLErrorCancelled && &*error.domain() == unsafe { NSURLErrorDomain } {
            return;
        }
        // "Frame load interrupted" (102): the response became a download or another policy took over.
        if error.code() == 102 && &*error.domain() == ns_string!("WebKitErrorDomain") {
            return;
        }
        *self.ivars().last_error.borrow_mut() =
            Some((error.domain().to_string(), error.code() as i64));
        // SAFETY: reading an immutable extern static and the userInfo dictionary.
        let failing = unsafe { error.userInfo().objectForKey(NSURLErrorFailingURLErrorKey) };
        let url = failing
            .and_then(|o| o.downcast::<NSURL>().ok())
            .and_then(|u| to_url(&u))
            // SAFETY: property getter on a live WKWebView on the main thread.
            .or_else(|| unsafe { web_view.URL() }.and_then(|u| to_url(&u)));
        if let (Some(kind), Some(url)) = (challenge::classify(error), url.clone()) {
            *self.ivars().cert_failed.borrow_mut() = Some(url.clone());
            self.emit(PageEvent::CertificateError { url, kind });
            return;
        }
        let reason = error.localizedDescription().to_string();
        self.emit(PageEvent::LoadFailed { url, reason });
    }
}

/// Turns a page-script message into an event. The page is untrusted: anything unexpected is dropped.
/// A local page's click on a link to a local file: the file's URL.
fn file_link(text: &str) -> Option<url::Url> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("t")?.as_str()? != "file" {
        return None;
    }
    let u = url::Url::parse(v.get("v")?.as_str()?).ok()?;
    (u.scheme() == "file").then_some(u)
}

fn script_event(text: &str) -> Option<PageEvent> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    match v.get("t")?.as_str()? {
        "paint" => Some(PageEvent::FirstPaint),
        "dirty" => Some(PageEvent::FormDirty(v.get("v")?.as_bool()?)),
        "icons" => {
            let list = v.get("v")?.as_array()?;
            // A page could post thousands; a handful is plenty to pick from.
            let list: Vec<_> = list.iter().take(32).cloned().collect();
            Some(PageEvent::IconLinks(
                serde_json::Value::Array(list).to_string(),
            ))
        }
        "hover" => {
            // The page is untrusted: a printable address of bounded length, or nothing.
            let text = v.get("v").and_then(|x| x.as_str()).map(|s| {
                s.chars()
                    .filter(|c| !c.is_control())
                    .take(2048)
                    .collect::<String>()
            });
            Some(PageEvent::LinkHover(text.filter(|s| !s.is_empty())))
        }
        // Reads are accepted only from the tracker's own handler (`read_event`).
        _ => None,
    }
}

/// A message from the reading tracker's world: only passages are understood.
fn read_event(text: &str) -> Option<PageEvent> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    (v.get("t")?.as_str()? == "read")
        .then(|| read_passages(&v))
        .flatten()
}

/// Passages a page says were read: at most 40, text and headings bounded, control characters
/// turned into spaces, dwell capped at an hour. Only for an http(s) page address.
fn read_passages(v: &serde_json::Value) -> Option<PageEvent> {
    let url = url::Url::parse(v.get("u")?.as_str()?).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let clean = |s: &str, max: usize| -> String {
        s.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(max)
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let passages: Vec<ReadPassage> = v
        .get("v")?
        .as_array()?
        .iter()
        .take(40)
        .filter_map(|p| {
            let text = clean(p.get("text")?.as_str()?, 2000);
            if text.is_empty() {
                return None;
            }
            let heading = p
                .get("h")
                .and_then(|h| h.as_str())
                .map(|h| clean(h, 200))
                .filter(|h| !h.is_empty());
            let ms = p
                .get("ms")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .min(3_600_000) as u32;
            Some(ReadPassage { text, heading, ms })
        })
        .collect();
    (!passages.is_empty()).then_some(PageEvent::ReadPassages { url, passages })
}

/// The size a page asked for with `window.open(url, name, "width=…,height=…")`: `Some` makes
/// it a small window instead of a tab. A missing side gets a usual size.
fn popup_size(features: &WKWindowFeatures) -> Option<(f64, f64)> {
    // SAFETY: property getters on live window features, on the main thread.
    let (w, h) = unsafe { (features.width(), features.height()) };
    if w.is_none() && h.is_none() {
        return None;
    }
    let side = |n: Option<Retained<objc2_foundation::NSNumber>>, d: f64| {
        n.map_or(d, |n| n.doubleValue()).clamp(200.0, 4000.0)
    };
    Some((side(w, 500.0), side(h, 600.0)))
}

pub(crate) fn to_url(url: &NSURL) -> Option<url::Url> {
    url.absoluteString()
        .and_then(|s| url::Url::parse(&s.to_string()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_links_parse_only_file_urls() {
        assert!(file_link(r#"{"t":"file","v":"file:///a/b.html"}"#).is_some());
        assert_eq!(file_link(r#"{"t":"file","v":"https://a.test/"}"#), None);
        assert_eq!(file_link(r#"{"t":"paint"}"#), None);
    }

    #[test]
    fn script_events_parse_and_reject_junk() {
        assert_eq!(
            script_event(r#"{"t":"paint"}"#),
            Some(PageEvent::FirstPaint)
        );
        assert_eq!(
            script_event(r#"{"t":"dirty","v":true}"#),
            Some(PageEvent::FormDirty(true))
        );
        assert_eq!(script_event(r#"{"t":"dirty","v":"yes"}"#), None);
        assert_eq!(
            script_event(r#"{"t":"hover","v":"https://a.test/x"}"#),
            Some(PageEvent::LinkHover(Some("https://a.test/x".into())))
        );
        assert_eq!(
            script_event(r#"{"t":"hover","v":null}"#),
            Some(PageEvent::LinkHover(None))
        );
        assert_eq!(script_event("not json"), None);
        // A page-world message can never be a read.
        assert_eq!(
            script_event(r#"{"t":"read","u":"https://a.test/p","v":[{"text":"hello world"}]}"#),
            None
        );
        assert_eq!(read_event(r#"{"t":"paint"}"#), None);
        assert_eq!(
            read_event(
                r#"{"t":"read","u":"https://a.test/p","v":[{"text":"Hello\u0007 world","h":"Intro","ms":4200},{"text":""}]}"#
            ),
            Some(PageEvent::ReadPassages {
                url: url::Url::parse("https://a.test/p").unwrap(),
                passages: vec![ReadPassage {
                    text: "Hello  world".into(),
                    heading: Some("Intro".into()),
                    ms: 4200
                }],
            })
        );
        assert_eq!(
            read_event(r#"{"t":"read","u":"file:///etc/passwd","v":[{"text":"x"}]}"#),
            None
        );
        assert_eq!(
            read_event(r#"{"t":"read","u":"https://a.test/","v":[]}"#),
            None
        );
        let flood = format!(
            r#"{{"t":"read","u":"https://a.test/","v":[{}]}}"#,
            vec![
                format!(
                    r#"{{"text":"{}","h":"{}","ms":99999999999}}"#,
                    "w".repeat(5000),
                    "h".repeat(500)
                );
                100
            ]
            .join(",")
        );
        let Some(PageEvent::ReadPassages { passages, .. }) = read_event(&flood) else {
            panic!()
        };
        assert_eq!(passages.len(), 40);
        assert_eq!(passages[0].text.chars().count(), 2000);
        assert_eq!(passages[0].heading.as_ref().unwrap().chars().count(), 200);
        assert_eq!(passages[0].ms, 3_600_000);
        assert_eq!(script_event(r#"{"t":"other"}"#), None);
        let many = format!(
            r#"{{"t":"icons","v":[{}]}}"#,
            vec![r#"{"href":"x"}"#; 100].join(",")
        );
        let Some(PageEvent::IconLinks(json)) = script_event(&many) else {
            panic!()
        };
        assert_eq!(
            serde_json::from_str::<Vec<serde_json::Value>>(&json)
                .unwrap()
                .len(),
            32
        );
    }
}
