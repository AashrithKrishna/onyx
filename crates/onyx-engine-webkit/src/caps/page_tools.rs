//! Page tools that need a `WKWebView` and nothing else: swipe and pinch switches, the pop-up
//! switch, running a script for its answer, a rectangle snapshot and the web archive.

use std::cell::Cell;
use std::rc::Rc;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::runtime::AnyObject;
use objc2::runtime::NSObjectProtocol;
use objc2::sel;
use objc2_app_kit::NSImage;
use objc2_foundation::{
    NSData, NSDictionary, NSError, NSPoint, NSRect, NSSize, NSString, NSURL, NSUserDefaults,
};
use objc2_web_kit::{WKContentWorld, WKSnapshotConfiguration};

use crate::WebKitPage;
use crate::gestures::OpenerSwipe;

/// The isolated world the app's own page scripts run in: they see the page's DOM but none of
/// its JavaScript, and the page cannot reach their variables or replace the functions they use.
pub const TOOLS_WORLD: &str = "onyx-page-tools";

impl WebKitPage {
    /// The user agent for the navigations this page makes from now on (`None`: the app's own,
    /// which is Safari's).
    pub fn set_custom_user_agent(&self, ua: Option<&str>) {
        // SAFETY: property setter on the main thread.
        unsafe {
            self.web_view()
                .setCustomUserAgent(ua.map(NSString::from_str).as_deref())
        };
    }

    /// WebKit's two-finger swipe back and forward on the page.
    pub fn set_swipe_navigation(&self, on: bool) {
        // SAFETY: property setter on the main thread.
        unsafe { self.web_view().setAllowsBackForwardNavigationGestures(on) };
    }

    /// Pinch to zoom the page (magnification, apart from the per-site page zoom). Turning it
    /// off puts the page back to its normal size.
    pub fn set_pinch_zoom(&self, on: bool) {
        let v = self.web_view();
        // SAFETY: property setters on the main thread.
        unsafe {
            v.setAllowsMagnification(on);
            if !on {
                v.setMagnification(1.0);
            }
        }
    }

    /// Puts a pinched page back to its normal size.
    pub fn reset_pinch(&self) {
        // SAFETY: property setter on the main thread.
        unsafe { self.web_view().setMagnification(1.0) };
    }

    /// The page's pinch magnification (1.0 normally).
    pub fn pinch(&self) -> f64 {
        // SAFETY: property getter on the main thread.
        unsafe { self.web_view().magnification() }
    }

    /// Swiping back on a page with no history calls `go` (if `available`). The page keeps the
    /// swipe whenever it scrolls sideways itself.
    pub fn set_opener_swipe(&self, available: Box<dyn Fn() -> bool>, go: Box<dyn Fn()>) {
        self.delegate
            .set_opener_swipe(Rc::new(OpenerSwipe { available, go }));
    }

    /// Runs `body` as an async function in the page, in an isolated world (it may `await` and `return`) and hands the
    /// result, as a JSON string, to `done`; `None` on a script error or `undefined`.
    pub fn run_async_script(&self, body: &str, done: Box<dyn FnOnce(Option<String>)>) {
        let wrapped = format!("return JSON.stringify(await (async () => {{ {body}\n}})());");
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |r: *mut AnyObject, _e: *mut NSError| {
            // SAFETY: WebKit passes the script's result (an NSString) or nil.
            let text = unsafe { r.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string());
            if let Some(done) = done.take() {
                done(text);
            }
        });
        let args = NSDictionary::<NSString, AnyObject>::new();
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.web_view()
                .callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(&wrapped),
                    Some(&args),
                    None,
                    &WKContentWorld::worldWithName(
                        &NSString::from_str(TOOLS_WORLD),
                        MainThreadMarker::from(self.web_view()),
                    ),
                    Some(&block),
                )
        };
    }

    /// Shows `html` as a page whose address is `base` (relative links and images resolve
    /// against it), in place of what the page shows now.
    pub fn load_html(&self, html: &str, base: &url::Url) {
        let base = NSURL::URLWithString(&NSString::from_str(base.as_str()));
        // SAFETY: a navigation on the main thread with valid strings.
        unsafe {
            self.web_view()
                .loadHTMLString_baseURL(&NSString::from_str(html), base.as_deref())
        };
    }

    /// The text selected in the page (empty when nothing is).
    pub fn selected_text(&self, done: Box<dyn FnOnce(String)>) {
        self.run_async_script(
            "return String(getSelection());",
            Box::new(move |r| {
                done(
                    r.and_then(|j| serde_json::from_str::<String>(&j).ok())
                        .unwrap_or_default(),
                )
            }),
        );
    }

    /// A PNG of `rect` (points in the web view's own coordinates, top left origin).
    pub fn snapshot_rect(
        &self,
        rect: (f64, f64, f64, f64),
        done: Box<dyn FnOnce(Option<Vec<u8>>)>,
    ) {
        let view = self.web_view();
        // SAFETY: WebKit initialiser and setters on the main thread.
        let config = unsafe {
            let c = WKSnapshotConfiguration::new(MainThreadMarker::from(view));
            c.setRect(NSRect::new(
                NSPoint::new(rect.0, rect.1),
                NSSize::new(rect.2, rect.3),
            ));
            c.setAfterScreenUpdates(false);
            c
        };
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
            // SAFETY: WebKit passes a valid NSImage or null.
            let png = unsafe { img.as_ref() }.and_then(crate::image::png);
            if let Some(done) = done.take() {
                done(png);
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe { view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &block) };
    }

    /// The page as a Safari web archive (`.webarchive`: the page and what it needs).
    pub fn web_archive(&self, done: Box<dyn FnOnce(Option<Vec<u8>>)>) {
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |data: *mut NSData, _e: *mut NSError| {
            // SAFETY: WebKit passes valid NSData or null.
            let bytes = unsafe { data.as_ref() }.map(|d| d.to_vec());
            if let Some(done) = done.take() {
                done(bytes);
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.web_view()
                .createWebArchiveDataWithCompletionHandler(&block)
        };
    }

    /// The page's own bytes as the server sent them (`fetch` of its address, same origin), for
    /// "View page source". `None` for a page that is not on the network.
    pub fn source_text(&self, done: Box<dyn FnOnce(Option<String>)>) {
        self.run_async_script(
            "if (!/^https?:/.test(location.protocol)) return null; \
             const r = await fetch(location.href, { cache: 'force-cache', credentials: 'same-origin' }); \
             return r.ok ? await r.text() : null;",
            Box::new(move |r| done(r.and_then(|j| serde_json::from_str::<Option<String>>(&j).ok().flatten()))),
        );
    }
}

/// Where WebKit saves the app-wide spell-checking choice when it is set.
const SPELL_KEY: &str = "WebContinuousSpellCheckingEnabled";

impl WebKitPage {
    /// The spell-checking choice WebKit last saved (unset counts as off); `None` when the web
    /// view cannot be told (see `private::set_continuous_spell_checking`).
    pub fn spell_checking(&self) -> Option<bool> {
        if !self
            .web_view()
            .respondsToSelector(sel!(_setContinuousSpellCheckingEnabledForTesting:))
        {
            return None;
        }
        Some(NSUserDefaults::standardUserDefaults().boolForKey(&NSString::from_str(SPELL_KEY)))
    }

    /// Turns spell checking while typing on or off for the whole app; `false` when it cannot.
    pub fn set_spell_checking(&self, on: bool) -> bool {
        crate::private::set_continuous_spell_checking(self.web_view(), on)
    }
}
