//! `WebKitPage`: a WKWebView behind the `PageView` trait.

use std::ffi::c_void;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::NSView;
use objc2_foundation::{
    NSKeyValueObservingOptions, NSObjectNSKeyValueObserverRegistration, NSPoint, NSRect, NSSize,
    NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration, WKWebsiteDataStore};
use onyx_engine::{PageEvent, PageView};

use crate::delegate::{NavigationDelegate, OBSERVED_KEYS, to_url};

pub struct WebKitPage {
    view: Retained<WKWebView>,
    // WKWebView holds its navigation delegate weakly, so the page owns it.
    delegate: Retained<NavigationDelegate>,
}

impl WebKitPage {
    /// A page in the default data store; `with_store` is the per-profile constructor.
    pub fn new(mtm: MainThreadMarker) -> Self {
        // SAFETY: class getter on the main thread.
        Self::with_store(mtm, &*unsafe { WKWebsiteDataStore::defaultDataStore(mtm) })
    }

    /// A page whose cookies and logins live in `store` (see `DataStores`).
    pub fn with_store(mtm: MainThreadMarker, store: &WKWebsiteDataStore) -> Self {
        // SAFETY: all calls are WebKit initialisers and setters on the main thread.
        let view = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(store);
            config
                .preferences()
                .setFraudulentWebsiteWarningEnabled(true);
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0));
            WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config)
        };
        #[cfg(debug_assertions)]
        // SAFETY: setter on the main thread.
        unsafe {
            view.setInspectable(true)
        };

        let delegate = NavigationDelegate::new(mtm);
        // SAFETY: the delegate outlives its registration: Drop unregisters it.
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            for key in OBSERVED_KEYS {
                view.addObserver_forKeyPath_options_context(
                    &delegate,
                    &NSString::from_str(key),
                    NSKeyValueObservingOptions::empty(),
                    std::ptr::null_mut::<c_void>(),
                );
            }
        }
        Self { view, delegate }
    }

    pub fn ns_view(&self) -> Retained<NSView> {
        Retained::into_super(self.view.clone())
    }

    /// The underlying web view, for the few callers that need WebKit itself.
    pub fn web_view(&self) -> &WKWebView {
        &self.view
    }
}

impl PageView for WebKitPage {
    fn load(&self, url: &url::Url) {
        let Some(ns_url) = NSURL::URLWithString(&NSString::from_str(url.as_str())) else {
            self.delegate.emit(PageEvent::LoadFailed {
                url: Some(url.clone()),
                reason: "This address can't be opened.".to_owned(),
            });
            return;
        };
        let request = NSURLRequest::requestWithURL(&ns_url);
        // SAFETY: loadRequest on the main thread with a valid request.
        unsafe { self.view.loadRequest(&request) };
    }

    fn go_back(&self) {
        // SAFETY: navigation method on the main thread.
        unsafe { self.view.goBack() };
    }

    fn go_forward(&self) {
        // SAFETY: navigation method on the main thread.
        unsafe { self.view.goForward() };
    }

    fn reload(&self) {
        // SAFETY: navigation method on the main thread.
        unsafe { self.view.reload() };
    }

    fn current_url(&self) -> Option<url::Url> {
        // SAFETY: property getter on the main thread.
        unsafe { self.view.URL() }.and_then(|u| to_url(&u))
    }

    fn set_event_sink(&self, sink: Box<dyn Fn(PageEvent)>) {
        self.delegate.set_sink(Rc::from(sink));
    }
}

impl Drop for WebKitPage {
    fn drop(&mut self) {
        // SAFETY: undoes exactly the registrations made in `new`; the view may
        // outlive the page (via `ns_view`), so it must stop calling the delegate.
        unsafe {
            for key in OBSERVED_KEYS {
                self.view
                    .removeObserver_forKeyPath(&self.delegate, &NSString::from_str(key));
            }
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
        }
    }
}
