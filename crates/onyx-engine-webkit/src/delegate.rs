//! Navigation delegate and KVO observer that turn WebKit callbacks into
//! `PageEvent`s.

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{
    NSError, NSString, NSURL, NSURLErrorCancelled, NSURLErrorDomain, NSURLErrorFailingURLErrorKey,
    ns_string,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationDelegate, WKUIDelegate, WKWebView,
    WKWebViewConfiguration, WKWindowFeatures,
};
use onyx_engine::PageEvent;

pub(crate) type Sink = Rc<dyn Fn(PageEvent)>;

/// Key paths observed on the web view.
pub(crate) const OBSERVED_KEYS: [&str; 4] = ["URL", "title", "canGoBack", "canGoForward"];

#[derive(Default)]
pub(crate) struct Ivars {
    sink: RefCell<Option<Sink>>,
}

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
    }

    // SAFETY: the method signature matches the WKUIDelegate protocol.
    unsafe impl WKUIDelegate for NavigationDelegate {
        /// Links with `target=_blank` and `window.open`. The host opens the tab, so no web view
        /// is returned and WebKit drops the request.
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            _web_view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> *mut WKWebView {
            // SAFETY: property getters on a live navigation action, on the main thread.
            let url = unsafe { action.request().URL() }.and_then(|u| to_url(&u));
            if let Some(url) = url {
                self.emit(PageEvent::OpenRequested { url });
            }
            std::ptr::null_mut()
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
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    pub(crate) fn set_sink(&self, sink: Sink) {
        *self.ivars().sink.borrow_mut() = Some(sink);
    }

    pub(crate) fn emit(&self, event: PageEvent) {
        // Clone out first so the sink may call back into the page.
        let sink = self.ivars().sink.borrow().clone();
        if let Some(sink) = sink {
            sink(event);
        }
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
        // SAFETY: reading an immutable extern static and the userInfo dictionary.
        let failing = unsafe { error.userInfo().objectForKey(NSURLErrorFailingURLErrorKey) };
        let url = failing
            .and_then(|o| o.downcast::<NSURL>().ok())
            .and_then(|u| to_url(&u))
            // SAFETY: property getter on a live WKWebView on the main thread.
            .or_else(|| unsafe { web_view.URL() }.and_then(|u| to_url(&u)));
        let reason = error.localizedDescription().to_string();
        self.emit(PageEvent::LoadFailed { url, reason });
    }
}

pub(crate) fn to_url(url: &NSURL) -> Option<url::Url> {
    url.absoluteString()
        .and_then(|s| url::Url::parse(&s.to_string()).ok())
}
