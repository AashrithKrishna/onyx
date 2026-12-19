//! `WebKitPage`: a WKWebView behind the `PageView` trait.

use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSImage, NSView};
use objc2_foundation::{
    NSData, NSError, NSKeyValueObservingOptions, NSNumber, NSObjectNSKeyValueObserverRegistration,
    NSPoint, NSRect, NSSize, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKContentWorld, WKInactiveSchedulingPolicy, WKMediaCaptureState, WKPreferences,
    WKSnapshotConfiguration, WKUserContentController, WKUserScript, WKUserScriptInjectionTime,
    WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};
use onyx_engine::link::LinkRouter;
use onyx_engine::{PageEvent, PageHost, PageView, WebFonts};

use crate::blocking::RuleLists;
use crate::menu::OnyxWebView;

use crate::delegate::{NavigationDelegate, OBSERVED_KEYS, to_url};
use crate::{Capture, extras, image, private, script};

/// What a hidden page may do while it isn't shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InactivePolicy {
    Suspend,
    Throttle,
    None,
}

/// Reasons not to put a page to sleep that WebKit knows about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Media {
    pub audio: bool,
    pub capture: bool,
}

pub struct WebKitPage {
    view: Retained<WKWebView>,
    prefs: Retained<WKPreferences>,
    // WKWebView holds its navigation delegate weakly, so the page owns it.
    pub(crate) delegate: Retained<NavigationDelegate>,
}

impl WebKitPage {
    /// A page in the default data store; `with_store` is the per-profile constructor.
    pub fn new(mtm: MainThreadMarker) -> Self {
        // SAFETY: class getter on the main thread.
        Self::with_store(mtm, &*unsafe { WKWebsiteDataStore::defaultDataStore(mtm) })
    }

    /// A page whose cookies and logins live in `store` (see `DataStores`).
    pub fn with_store(mtm: MainThreadMarker, store: &WKWebsiteDataStore) -> Self {
        Self::with_store_configured(mtm, store, |_| {})
    }

    /// `with_store`, letting `configure` adjust the configuration (its data store already set)
    /// before the web view is made, e.g. to attach an extension controller.
    pub fn with_store_configured(
        mtm: MainThreadMarker,
        store: &WKWebsiteDataStore,
        configure: impl FnOnce(&WKWebViewConfiguration),
    ) -> Self {
        // Each page has its own preferences so its hidden-page policy can change alone.
        // SAFETY: all calls are WebKit initialisers and setters on the main thread.
        let (config, prefs) = unsafe {
            let prefs = new_prefs(mtm);
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(store);
            config.setPreferences(&prefs);
            // Without "Version/… Safari/…" sites such as Google treat Onyx as an old, unknown browser.
            config.setApplicationNameForUserAgent(Some(&NSString::from_str(&safari_ua_suffix())));
            (config, prefs)
        };
        configure(&config);
        Self::from_config(mtm, &config, prefs)
    }

    /// A page for the web view WebKit asked for (`window.open`, `target=_blank`): made from the
    /// configuration WebKit passed, so it shares the opener's process and data store and
    /// `window.opener` works. It starts with the opener's host, rule lists and auth host.
    pub(crate) fn adopt(
        mtm: MainThreadMarker,
        config: &WKWebViewConfiguration,
        opener: &NavigationDelegate,
    ) -> Self {
        let prefs = new_prefs(mtm);
        // SAFETY: setters on a configuration that is not in use yet, on the main thread. A
        // content controller of its own, so the new page's messages don't reach the opener's
        // delegate (the passed one is shared with the opener).
        unsafe {
            config.setPreferences(&prefs);
            config.setUserContentController(&WKUserContentController::new(mtm));
        }
        let page = Self::from_config(mtm, config, prefs);
        if let Some(h) = opener.host() {
            page.delegate.set_host(h);
        }
        if let Some(l) = opener.rule_lists() {
            page.delegate.set_rule_lists(l);
        }
        if let Some(a) = opener.auth_host() {
            page.delegate.set_auth_host(a);
        }
        page.delegate.fingerprint().set(opener.fingerprint().get());
        page.delegate.real_popups().set(true);
        page
    }

    /// The web view, delegates, script and observers for `config`: shared by every constructor.
    fn from_config(
        mtm: MainThreadMarker,
        config: &WKWebViewConfiguration,
        prefs: Retained<WKPreferences>,
    ) -> Self {
        let delegate = NavigationDelegate::new(mtm);
        // SAFETY: all calls are WebKit initialisers and setters on the main thread.
        let view = unsafe {
            silence_config(config);
            let content = config.userContentController();
            let user_script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(script::SOURCE),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
            );
            content.addUserScript(&user_script);
            content.addScriptMessageHandler_name(
                ProtocolObject::from_ref(&*delegate),
                &NSString::from_str(script::HANDLER),
            );
            // The reading tracker lives in a named content world with its own handler, so a
            // page's scripts cannot post reads.
            let world = WKContentWorld::worldWithName(&NSString::from_str(script::READ_WORLD), mtm);
            let read_script =
                WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(script::READ_SOURCE),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                    &world,
                );
            content.addUserScript(&read_script);
            content.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*delegate),
                &world,
                &NSString::from_str(script::READ_HANDLER),
            );
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0));
            Retained::into_super(OnyxWebView::new(mtm, frame, config))
        };
        #[cfg(debug_assertions)]
        // SAFETY: setter on the main thread.
        unsafe {
            view.setInspectable(true)
        };
        silence_view(&view);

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
        Self {
            view,
            prefs,
            delegate,
        }
    }

    /// Lets `window.open` and `target=_blank` hand the host a real new page (`PageEvent::
    /// PopupOpened`, then `take_popup`) instead of a plain request to open a URL.
    pub fn set_real_popups(&self, on: bool) {
        self.delegate.real_popups().set(on);
    }

    /// Starts the web content process now (an empty script, so no history entry is made), so a
    /// page made ahead of time pays the launch before anyone waits for it.
    pub fn warm_up(&self) {
        let done = RcBlock::new(|_result: *mut AnyObject, _err: *mut NSError| {});
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.view
                .evaluateJavaScript_completionHandler(&NSString::from_str("0"), Some(&done))
        };
    }

    /// Silences the page for good (the hidden frame test uses this).
    pub fn mute(&self) {
        private::set_audio_muted(&self.view, true);
    }

    pub fn ns_view(&self) -> Retained<NSView> {
        Retained::into_super(self.view.clone())
    }

    /// The underlying web view, for the few callers that need WebKit itself.
    pub fn web_view(&self) -> &WKWebView {
        &self.view
    }

    /// Whether scripts may open windows with no click (`false`: WebKit refuses those itself
    /// and never asks the host). Links and `window.open` inside a click always work.
    pub fn set_automatic_popups(&self, on: bool) {
        // SAFETY: property setter on the page's own preferences, on the main thread.
        unsafe { self.prefs.setJavaScriptCanOpenWindowsAutomatically(on) };
    }

    pub fn automatic_popups(&self) -> bool {
        // SAFETY: property getter on the page's own preferences, on the main thread.
        unsafe { self.prefs.javaScriptCanOpenWindowsAutomatically() }
    }

    pub fn set_inactive_policy(&self, policy: InactivePolicy) {
        let p = match policy {
            InactivePolicy::Suspend => WKInactiveSchedulingPolicy::Suspend,
            InactivePolicy::Throttle => WKInactiveSchedulingPolicy::Throttle,
            InactivePolicy::None => WKInactiveSchedulingPolicy::None,
        };
        // SAFETY: setter on the page's own preferences, on the main thread.
        unsafe { self.prefs.setInactiveSchedulingPolicy(p) };
    }

    /// The back/forward list and scroll positions, as WebKit's opaque blob.
    pub fn interaction_state(&self) -> Option<Vec<u8>> {
        // SAFETY: property getters on the main thread.
        unsafe { self.view.backForwardList().currentItem() }?;
        // SAFETY: as above; WebKit returns NSData on macOS.
        let state = unsafe { self.view.interactionState() }?;
        Some(state.downcast::<NSData>().ok()?.to_vec())
    }

    /// The record of what `interaction_state` misses: typed text, media positions and the page
    /// zoom, as JSON for `restore_extras`. Not for private windows (the caller checks). The page
    /// may be hidden or detached, but it must stay alive until `done` runs.
    pub fn capture_extras(&self, done: Box<dyn FnOnce(Capture)>) {
        let zoom = onyx_engine::caps::PageZoom::zoom(self);
        let url = onyx_engine::PageView::current_url(self);
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |result: *mut AnyObject, err: *mut NSError| {
            // SAFETY: WebKit passes the script's result (a string or null) or nil.
            let answer = unsafe { result.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string());
            if let Some(done) = done.take() {
                done(if !err.is_null() {
                    Capture::Failed
                } else {
                    extras::merge_record(answer.as_deref(), zoom, url.as_ref())
                });
            }
        });
        self.eval_in_client_world(extras::CAPTURE, &block);
    }

    /// Puts a `capture_extras` record back once the page has loaded: fills empty fields (never
    /// submitting), seeks media (never playing) and sets the zoom. Returns false for a record
    /// that is not valid or is for another address than the page now has.
    pub fn restore_extras(&self, record: &str) -> bool {
        let current = onyx_engine::PageView::current_url(self);
        let Some((zoom, js)) = extras::restore_plan(record, current.as_ref()) else {
            return false;
        };
        if let Some(z) = zoom {
            onyx_engine::caps::PageZoom::set_zoom(self, z);
        }
        let none = RcBlock::new(|_: *mut AnyObject, _: *mut NSError| {});
        self.eval_in_client_world(&js, &none);
        true
    }

    /// Runs `js` in this app's own content world (the page's scripts cannot see or touch it).
    fn eval_in_client_world(
        &self,
        js: &str,
        block: &RcBlock<dyn Fn(*mut AnyObject, *mut NSError)>,
    ) {
        // SAFETY: main thread; WebKit keeps the block until it runs.
        unsafe {
            let world = WKContentWorld::defaultClientWorld(MainThreadMarker::from(&*self.view));
            self.view
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(js),
                    None,
                    &world,
                    Some(block),
                );
        }
    }

    /// Restores a saved state and reloads its current page, as Back would show it. Returns
    /// false if WebKit didn't accept the state; the caller then loads the URL itself.
    pub fn restore_state(&self, state: &[u8]) -> bool {
        let data = NSData::with_bytes(state);
        // SAFETY: setter and navigation on the main thread; WebKit validates the blob and
        // ignores one it can't read.
        unsafe {
            self.view.setInteractionState(Some(&data));
            // Setting the state may already navigate to its current item; a reload on top of
            // that navigation stalled the wake (1.7 s before the load started).
            self.view.backForwardList().currentItem().is_some()
                && (self.view.isLoading() || self.view.reload().is_some())
        }
    }

    /// A JPEG of the visible page, `pixels` wide (0: the page's own full sharp size, for the
    /// picture a sleeping tab shows), delivered to `done` (`None` on failure). Take it while the
    /// view is in a window: a detached view can draw blank.
    pub fn snapshot_jpeg(&self, pixels: f64, done: Box<dyn FnOnce(Option<Vec<u8>>)>) {
        let full = pixels <= 0.0;
        let scale = self
            .view
            .window()
            .map(|w| w.backingScaleFactor())
            .filter(|s| *s > 0.0)
            .unwrap_or(2.0);
        // SAFETY: WebKit initialiser and setters on the main thread.
        let config = unsafe {
            let c = WKSnapshotConfiguration::new(MainThreadMarker::from(&*self.view));
            let points = if full {
                self.view.frame().size.width
            } else {
                pixels / scale
            };
            c.setSnapshotWidth(Some(&NSNumber::new_f64(points)));
            c.setAfterScreenUpdates(false);
            c
        };
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
            // SAFETY: WebKit passes a valid NSImage or null.
            // A sleeping tab's picture must look like the page: high quality when full size.
            let quality = if full || pixels > 600.0 { 0.85 } else { 0.5 };
            let jpeg = unsafe { img.as_ref() }.and_then(|i| image::jpeg(i, quality));
            if let Some(done) = done.take() {
                done(jpeg);
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.view
                .takeSnapshotWithConfiguration_completionHandler(Some(&config), &block)
        };
    }

    /// [`WebKitPage::snapshot_jpeg`] with the encoding off the main thread: `taken` runs on the
    /// main thread as soon as the bitmap is in hand (`false`: no picture), and `encoded` gets
    /// the JPEG on a thread of its own.
    pub fn snapshot_jpeg_off_main(
        &self,
        pixels: f64,
        taken: Box<dyn FnOnce(bool)>,
        encoded: Box<dyn FnOnce(Vec<u8>) + Send>,
    ) {
        struct Bitmap(Retained<objc2_core_graphics::CGImage>);
        // SAFETY: a CGImage is immutable and thread-safe to read.
        unsafe impl Send for Bitmap {}
        let scale = self
            .view
            .window()
            .map(|w| w.backingScaleFactor())
            .filter(|s| *s > 0.0)
            .unwrap_or(2.0);
        // SAFETY: WebKit initialiser and setters on the main thread.
        let config = unsafe {
            let c = WKSnapshotConfiguration::new(MainThreadMarker::from(&*self.view));
            c.setSnapshotWidth(Some(&NSNumber::new_f64(pixels / scale)));
            c.setAfterScreenUpdates(false);
            c
        };
        let state = Cell::new(Some((taken, encoded)));
        let quality = if pixels > 600.0 { 0.85 } else { 0.5 };
        let block = RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
            let Some((taken, encoded)) = state.take() else {
                return;
            };
            // SAFETY: WebKit passes a valid NSImage or null.
            let cg = unsafe { img.as_ref() }.and_then(|i| unsafe {
                i.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None)
            });
            match cg {
                Some(cg) => {
                    taken(true);
                    let bitmap = Bitmap(cg);
                    std::thread::spawn(move || {
                        let bitmap = bitmap;
                        if let Some(jpeg) = image::jpeg_of(&bitmap.0, quality) {
                            encoded(jpeg);
                        }
                    });
                }
                None => taken(false),
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.view
                .takeSnapshotWithConfiguration_completionHandler(Some(&config), &block)
        };
    }

    pub fn media(&self) -> Media {
        // SAFETY: property getters on the main thread.
        let (camera, mic) = unsafe {
            (
                self.view.cameraCaptureState(),
                self.view.microphoneCaptureState(),
            )
        };
        let capture = camera != WKMediaCaptureState::None
            || mic != WKMediaCaptureState::None
            || private::is_capturing_display(&self.view).unwrap_or(false);
        Media {
            audio: private::is_playing_audio(&self.view).unwrap_or(false),
            capture,
        }
    }

    /// Main-frame PDFs are handed to the host as `PageEvent::OpenPdf` (the navigation is
    /// cancelled) instead of opening in this web view.
    pub fn set_pdf_handoff(&self, on: bool) {
        self.delegate.pdf_handoff().set(on);
    }

    /// Main-frame Word documents are handed to the host as `PageEvent::OpenWord`.
    pub fn set_word_handoff(&self, on: bool) {
        self.delegate.word_handoff().set(on);
    }

    /// Puts this page under `lists`: they apply to every navigation it makes.
    pub fn use_rule_lists(&self, lists: Rc<RuleLists>) {
        self.delegate.set_rule_lists(lists);
    }

    /// Loads the address whose certificate was refused again, after the host allowed it.
    pub fn reload_after_exception(&self) {
        if let Some(url) = self.delegate.take_cert_failed() {
            self.load(&url);
        }
    }

    /// The error domain and code behind the last `PageEvent::LoadFailed` (cancelled loads and
    /// interrupted frames never set it). The event itself carries only a description.
    pub fn last_load_error(&self) -> Option<(String, i64)> {
        self.delegate.last_error()
    }

    /// The host the page currently has, so a feature can wrap it and delegate to it.
    pub fn host(&self) -> Option<Rc<dyn PageHost>> {
        self.delegate.host()
    }

    /// Whether WebKit's fraudulent-site warning (Safe Browsing) is on. It always is.
    pub fn safe_browsing_enabled(&self) -> bool {
        // SAFETY: getter on the page's own preferences, on the main thread.
        unsafe { self.prefs.isFraudulentWebsiteWarningEnabled() }
    }

    /// The host last given to `set_host`, so a feature can wrap it.
    pub fn current_host(&self) -> Option<Rc<dyn onyx_engine::PageHost>> {
        self.delegate.host()
    }

    /// Starts a download of `url` in this page's session. The host hears of it through
    /// `PageHost::download` like any other, so naming and quarantine still apply.
    pub fn download_url(&self, url: &url::Url) {
        let Some(ns_url) = NSURL::URLWithString(&NSString::from_str(url.as_str())) else {
            return;
        };
        let request = NSURLRequest::requestWithURL(&ns_url);
        let delegate = self.delegate.clone();
        let block = RcBlock::new(move |d: std::ptr::NonNull<objc2_web_kit::WKDownload>| {
            // SAFETY: WebKit passes a live download, on the main thread.
            crate::download::attach(&delegate, unsafe { d.as_ref() }, false);
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.view
                .startDownloadUsingRequest_completionHandler(&request, &block)
        };
    }

    /// The page came from a POST: reloading it would send the form again.
    pub fn loaded_by_post(&self) -> bool {
        self.delegate.loaded_by_post().get()
    }

    /// A JavaScript alert, confirm or prompt is waiting for the owner.
    pub fn dialog_pending(&self) -> bool {
        self.delegate.dialogs_open().get() > 0
    }

    pub fn web_process_id(&self) -> Option<i32> {
        private::web_process_identifier(&self.view)
    }
}

/// What a local page may read: its own folder, so its pictures and styles load. A file straight
/// in `/` or a volume root gets the file alone, never the whole disk or drive.
pub fn file_read_scope(path: &std::path::Path) -> Option<url::Url> {
    let dir = path.parent()?;
    let depth = dir.components().count();
    // Folders full of unrelated files: a page there reads only itself, so a downloaded page
    // can't read the other downloads or the home folder.
    let shared = dir.starts_with("/Users")
        && (depth <= 3
            || (depth == 4
                && dir.file_name().is_some_and(|n| {
                    matches!(n.to_str(), Some("Downloads" | "Desktop" | "Documents"))
                })));
    let shallow = depth <= 1
        || shared
        || (dir.starts_with("/Volumes") && depth <= 3)
        || (dir.starts_with("/System/Volumes") && depth <= 4);
    if shallow {
        url::Url::from_file_path(path).ok()
    } else {
        url::Url::from_directory_path(dir).ok()
    }
}

/// Loads a `file:` URL with read access to its folder (WebKit loads a file only with access
/// granted). False when `url` isn't a usable file URL; the caller then loads it plainly.
pub(crate) fn load_file_url(view: &WKWebView, url: &url::Url) -> bool {
    let (Some(ns_url), Some(scope)) = (
        NSURL::URLWithString(&NSString::from_str(url.as_str())),
        url.to_file_path()
            .ok()
            .and_then(|p| file_read_scope(&p))
            .and_then(|d| NSURL::URLWithString(&NSString::from_str(d.as_str()))),
    ) else {
        return false;
    };
    // SAFETY: loadFileURL on the main thread with valid file URLs.
    unsafe { view.loadFileURL_allowingReadAccessToURL(&ns_url, &scope) };
    true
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
        if url.scheme() == "file" && load_file_url(&self.view, url) {
            return;
        }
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

    fn set_host(&self, host: Rc<dyn PageHost>) {
        self.delegate.set_host(host);
    }

    fn set_web_fonts(&self, fonts: &WebFonts) {
        crate::fonts::apply(&self.prefs, fonts);
    }

    fn set_link_router(&self, router: Rc<dyn LinkRouter>) {
        if let Some(v) = self.view.downcast_ref::<OnyxWebView>() {
            v.set_router(router);
        }
    }

    fn page_text(&self, done: Box<dyn FnOnce(Option<String>)>) {
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |result: *mut AnyObject, _err: *mut NSError| {
            // SAFETY: WebKit passes the script's result (an NSString here, NSNull for null) or nil.
            let text = unsafe { result.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string());
            if let Some(done) = done.take() {
                done(text);
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.view.evaluateJavaScript_completionHandler(
                &NSString::from_str(script::PAGE_TEXT),
                Some(&block),
            )
        };
    }

    fn site_name(&self, done: Box<dyn FnOnce(Option<String>)>) {
        crate::site_name::read(&self.view, done);
    }
}

impl WebKitPage {
    /// Turns the page script's reading tracker on or off (it is off until told: private windows
    /// and Remember what you read being off never turn it on). Call after each load and when the
    /// setting changes.
    pub fn set_reading(&self, on: bool) {
        let js = format!("window.__onyxReading && window.__onyxReading({on})");
        self.eval_in_reading_world(&js, None);
    }

    /// Runs `js` in the reading tracker's content world (the self-test asks it its state).
    pub fn eval_in_reading_world(
        &self,
        js: &str,
        block: Option<&RcBlock<dyn Fn(*mut AnyObject, *mut NSError)>>,
    ) {
        // SAFETY: main thread; WebKit keeps the block until it runs.
        unsafe {
            let world = WKContentWorld::worldWithName(
                &NSString::from_str(script::READ_WORLD),
                MainThreadMarker::from(&*self.view),
            );
            self.view
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(js),
                    None,
                    &world,
                    block.map(|b| &**b),
                );
        }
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
            // The content controller retains the delegate as a message handler.
            self.view
                .configuration()
                .userContentController()
                .removeScriptMessageHandlerForName(&NSString::from_str(script::HANDLER));
            self.view
                .configuration()
                .userContentController()
                .removeScriptMessageHandlerForName_contentWorld(
                    &NSString::from_str(script::READ_HANDLER),
                    &WKContentWorld::worldWithName(
                        &NSString::from_str(script::READ_WORLD),
                        MainThreadMarker::from(&*self.view),
                    ),
                );
        }
    }
}

fn new_prefs(mtm: MainThreadMarker) -> Retained<WKPreferences> {
    // SAFETY: all calls are WebKit initialisers and setters on the main thread.
    unsafe {
        let prefs = WKPreferences::new(mtm);
        prefs.setFraudulentWebsiteWarningEnabled(true);
        // Off by default in WKWebView: without it sites say "your browser doesn't support
        // full screen" (YouTube's full-screen button, video players, games).
        prefs.setElementFullscreenEnabled(true);
        prefs.setInactiveSchedulingPolicy(WKInactiveSchedulingPolicy::Suspend);
        crate::fonts::apply(&prefs, &crate::fonts::current());
        private::throttle_hidden_pages(&prefs);
        prefs
    }
}

/// Debug runs with `ONYX_DEBUG_HEADLESS` must make no sound: no media plays without a user
/// gesture, and the page is muted.
fn silent_run() -> bool {
    cfg!(debug_assertions) && std::env::var_os("ONYX_DEBUG_HEADLESS").is_some()
}

pub(crate) fn silence_config(config: &WKWebViewConfiguration) {
    if silent_run() {
        // SAFETY: a setter on the main thread.
        unsafe {
            config.setMediaTypesRequiringUserActionForPlayback(
                objc2_web_kit::WKAudiovisualMediaTypes::All,
            )
        };
    }
}

pub(crate) fn silence_view(view: &WKWebView) {
    if silent_run() {
        crate::private::set_audio_muted(view, true);
    }
}

/// The Safari part of the user agent, matching the Safari this Mac has (WebKit is shared).
pub fn safari_ua_suffix() -> String {
    static SUFFIX: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SUFFIX
        .get_or_init(|| {
            let version =
                std::fs::read_to_string("/Applications/Safari.app/Contents/version.plist")
                    .ok()
                    .and_then(|s| short_version(&s))
                    .unwrap_or_else(|| "18.0".to_string());
            format!("Version/{version} Safari/605.1.15")
        })
        .clone()
}

/// `CFBundleShortVersionString` from a plist's XML text.
fn short_version(plist: &str) -> Option<String> {
    let after = plist
        .split("<key>CFBundleShortVersionString</key>")
        .nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    let end = after[start..].find("</string>")? + start;
    Some(after[start..end].trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod ua_tests {
    #[test]
    fn reads_the_short_version() {
        let p = "<dict><key>CFBundleShortVersionString</key>\n<string>27.3</string></dict>";
        assert_eq!(super::short_version(p).as_deref(), Some("27.3"));
        assert!(super::safari_ua_suffix().starts_with("Version/"));
    }
}

#[cfg(test)]
mod scope_tests {
    use super::file_read_scope;
    use std::path::Path;

    #[test]
    fn a_local_page_reads_its_own_folder_never_a_root() {
        let s = |p: &str| file_read_scope(Path::new(p)).map(|u| u.to_string());
        assert_eq!(
            s("/Users/me/Downloads/a.html").as_deref(),
            Some("file:///Users/me/Downloads/a.html")
        );
        assert_eq!(
            s("/Users/me/a.html").as_deref(),
            Some("file:///Users/me/a.html")
        );
        assert_eq!(
            s("/Users/me/Downloads/site/a.html").as_deref(),
            Some("file:///Users/me/Downloads/site/")
        );
        assert_eq!(
            s("/System/Volumes/Data/a.html").as_deref(),
            Some("file:///System/Volumes/Data/a.html")
        );
        assert_eq!(
            s("/Users/me/.config/ponytail/band/board.html").as_deref(),
            Some("file:///Users/me/.config/ponytail/band/")
        );
        assert_eq!(
            s("/Users/me/.site/a.html").as_deref(),
            Some("file:///Users/me/.site/")
        );
        assert_eq!(s("/a.html").as_deref(), Some("file:///a.html"));
        assert_eq!(
            s("/Volumes/Disk/a.html").as_deref(),
            Some("file:///Volumes/Disk/a.html")
        );
        assert_eq!(
            s("/Volumes/Disk/site/a.html").as_deref(),
            Some("file:///Volumes/Disk/site/")
        );
    }
}
