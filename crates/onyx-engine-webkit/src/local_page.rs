//! `LocalPage`: a web view that shows a page bundled with Onyx (the welcome tour) and talks to
//! the app through one narrow message handler.
//!
//! - Files come from `root` through an `onyx://<host>/…` scheme handler: only `html css js svg
//!   png`, never outside `root` (no `..`, no symlink out), every reply with a strict CSP and
//!   `no-store`. Any other host is a 404.
//! - The data store is non-persistent; every navigation off `onyx://<host>` and every new
//!   window is refused, and the CSP's `connect-src 'none'` stops fetch and XHR.
//! - Messages reach `on_message` only from the main frame of `onyx://<host>`.

use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{
    NSData, NSDictionary, NSError, NSHTTPURLResponse, NSPoint, NSRect, NSSize, NSString, NSURL,
    NSURLRequest,
};
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKPreferences,
    WKScriptMessage, WKScriptMessageHandler, WKUIDelegate, WKURLSchemeHandler, WKURLSchemeTask,
    WKUserContentController, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};

/// The URL scheme every local page uses.
pub const SCHEME: &str = "onyx";
/// The message handler's name: `window.webkit.messageHandlers.onyx`.
pub const HANDLER: &str = "onyx";

pub const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; connect-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

const TYPES: [(&str, &str); 5] = [
    ("html", "text/html; charset=utf-8"),
    ("css", "text/css; charset=utf-8"),
    ("js", "text/javascript; charset=utf-8"),
    ("svg", "image/svg+xml"),
    ("png", "image/png"),
];

/// The file and MIME type `url` names under `root`, or `None` (a 404): another scheme or host,
/// a `.`/`..` segment (raw or percent-encoded), a path leaving `root` through a symlink, or a
/// type not in the list.
pub fn resolve(root: &Path, host: &str, url: &str) -> Option<(PathBuf, &'static str)> {
    let u = url::Url::parse(url).ok()?;
    if u.scheme() != SCHEME || u.host_str()? != host || u.port().is_some() {
        return None;
    }
    let mut rel = PathBuf::new();
    for seg in u.path().split('/').filter(|s| !s.is_empty()) {
        let seg = percent_encoding::percent_decode_str(seg)
            .decode_utf8()
            .ok()?;
        if seg.contains(['/', '\\', '\0']) {
            return None;
        }
        let mut c = Path::new(seg.as_ref()).components();
        match (c.next(), c.next()) {
            (Some(Component::Normal(_)), None) => rel.push(seg.as_ref()),
            _ => return None,
        }
    }
    if rel.as_os_str().is_empty() {
        rel.push("index.html");
    }
    let ext = rel.extension()?.to_str()?.to_ascii_lowercase();
    let mime = TYPES.iter().find(|(e, _)| *e == ext)?.1;
    let root = root.canonicalize().ok()?;
    let file = root.join(rel).canonicalize().ok()?;
    (file.starts_with(&root) && file.is_file()).then_some((file, mime))
}

/// True for `onyx://<host>/…`, the only place the page may go.
fn on_origin(url: Option<&NSURL>, host: &str) -> bool {
    url.and_then(|u| u.absoluteString())
        .and_then(|s| url::Url::parse(&s.to_string()).ok())
        .is_some_and(|u| u.scheme() == SCHEME && u.host_str() == Some(host) && u.port().is_none())
}

type OnMessage = RefCell<Option<Box<dyn Fn(&str)>>>;

struct Ivars {
    root: PathBuf,
    host: String,
    on_message: OnMessage,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxLocalPageDelegate"]
    #[ivars = Ivars]
    struct LocalDelegate;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for LocalDelegate {}

    // SAFETY: the method signatures match WKURLSchemeHandler.
    unsafe impl WKURLSchemeHandler for LocalDelegate {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start_task(&self, _web_view: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            self.serve(task);
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop_task(&self, _web_view: &WKWebView, _task: &ProtocolObject<dyn WKURLSchemeTask>) {
            // Every task finishes inside `start_task`; nothing is left to cancel.
        }
    }

    // SAFETY: the method signature matches WKScriptMessageHandler.
    unsafe impl WKScriptMessageHandler for LocalDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: property getters on a message delivered on the main thread.
            let (frame, body) = unsafe { (message.frameInfo(), message.body()) };
            // SAFETY: as above.
            let origin = unsafe { frame.securityOrigin() };
            // SAFETY: as above.
            let (main, proto, host) =
                unsafe { (frame.isMainFrame(), origin.protocol(), origin.host()) };
            let ivars = self.ivars();
            if !main || proto.to_string() != SCHEME || host.to_string() != ivars.host {
                return;
            }
            let Ok(text) = body.downcast::<NSString>() else {
                return;
            };
            if let Some(f) = ivars.on_message.borrow().as_ref() {
                f(&text.to_string());
            }
        }
    }

    // SAFETY: the method signature matches WKNavigationDelegate.
    unsafe impl WKNavigationDelegate for LocalDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_policy(
            &self,
            _web_view: &WKWebView,
            action: &WKNavigationAction,
            handler: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // SAFETY: property getters on a live navigation action, on the main thread.
            let (url, main) = unsafe {
                (
                    action.request().URL(),
                    action.targetFrame().is_none_or(|f| f.isMainFrame()),
                )
            };
            // A subframe may hold an inline document (it inherits the page's CSP); nothing
            // else leaves the origin.
            let inline = !main
                && url
                    .as_deref()
                    .and_then(|u| u.absoluteString())
                    .is_some_and(|s| {
                        matches!(s.to_string().as_str(), "about:srcdoc" | "about:blank")
                    });
            let policy = if inline || on_origin(url.as_deref(), &self.ivars().host) {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            };
            handler.call((policy,));
        }
    }

    // SAFETY: the method signature matches WKUIDelegate.
    unsafe impl WKUIDelegate for LocalDelegate {
        /// `window.open` and `target=_blank`: refused.
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            _web_view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            _action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> *mut WKWebView {
            std::ptr::null_mut()
        }
    }
);

impl LocalDelegate {
    fn serve(&self, task: &ProtocolObject<dyn WKURLSchemeTask>) {
        // SAFETY: property getters on a live task, on the main thread.
        let Some(url) = (unsafe { task.request().URL() }) else {
            return fail(task);
        };
        let text = url
            .absoluteString()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let ivars = self.ivars();
        let found = resolve(&ivars.root, &ivars.host, &text)
            .and_then(|(file, mime)| Some((std::fs::read(file).ok()?, mime)));
        let (status, mime, body) = match found {
            Some((body, mime)) => (200, mime, body),
            None => (404, "text/plain; charset=utf-8", b"Not found".to_vec()),
        };
        let keys = [
            NSString::from_str("Content-Type"),
            NSString::from_str("Content-Security-Policy"),
            NSString::from_str("Cache-Control"),
            NSString::from_str("X-Content-Type-Options"),
        ];
        let values = [
            NSString::from_str(mime),
            NSString::from_str(CSP),
            NSString::from_str("no-store"),
            NSString::from_str("nosniff"),
        ];
        let keys: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
        let headers = NSDictionary::from_retained_objects(&keys, &values);
        let response = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
            objc2::AnyThread::alloc(),
            &url,
            status,
            Some(&NSString::from_str("HTTP/1.1")),
            Some(&headers),
        );
        let Some(response) = response else {
            return fail(task);
        };
        // SAFETY: the task is live and started; each callback is made once, in order.
        unsafe {
            task.didReceiveResponse(&response);
            task.didReceiveData(&NSData::with_bytes(&body));
            task.didFinish();
        }
    }
}

fn fail(task: &ProtocolObject<dyn WKURLSchemeTask>) {
    let error = NSError::new(-1100, &NSString::from_str("NSURLErrorDomain"));
    // SAFETY: the task is live and started, and this is its only callback.
    unsafe { task.didFailWithError(&error) };
}

/// A bundled page in its own web view.
pub struct LocalPage {
    view: Retained<WKWebView>,
    delegate: Retained<LocalDelegate>,
    host: String,
}

impl LocalPage {
    pub fn new(
        mtm: MainThreadMarker,
        root: PathBuf,
        host: &str,
        on_message: Box<dyn Fn(&str)>,
    ) -> LocalPage {
        let delegate = LocalDelegate::alloc(mtm).set_ivars(Ivars {
            root,
            host: host.to_owned(),
            on_message: RefCell::new(Some(on_message)),
        });
        // SAFETY: NSObject's designated initialiser.
        let delegate: Retained<LocalDelegate> = unsafe { msg_send![super(delegate), init] };
        // SAFETY: WebKit initialisers and setters on the main thread; the configuration
        // retains the scheme handler, the content controller retains the message handler
        // until `destroy` removes it.
        let view = unsafe {
            let prefs = WKPreferences::new(mtm);
            prefs.setFraudulentWebsiteWarningEnabled(true);
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            config.setPreferences(&prefs);
            crate::view::silence_config(&config);
            config.setURLSchemeHandler_forURLScheme(
                Some(ProtocolObject::from_ref(&*delegate)),
                &NSString::from_str(SCHEME),
            );
            config.userContentController().addScriptMessageHandler_name(
                ProtocolObject::from_ref(&*delegate),
                &NSString::from_str(HANDLER),
            );
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0));
            let view =
                WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config);
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            #[cfg(debug_assertions)]
            view.setInspectable(true);
            crate::view::silence_view(&view);
            view
        };
        LocalPage {
            view,
            delegate,
            host: host.to_owned(),
        }
    }

    pub fn view(&self) -> Retained<WKWebView> {
        self.view.clone()
    }

    /// Loads `onyx://<host>/<path>`.
    pub fn load(&self, path: &str) {
        let url = format!("{SCHEME}://{}/{}", self.host, path.trim_start_matches('/'));
        let Some(url) = NSURL::URLWithString(&NSString::from_str(&url)) else {
            return;
        };
        // SAFETY: main thread; the request is a valid object.
        unsafe { self.view.loadRequest(&NSURLRequest::requestWithURL(&url)) };
    }

    /// Runs `js` in this page's main frame.
    pub fn post(&self, js: &str) {
        // SAFETY: main thread; no completion handler.
        unsafe {
            self.view
                .evaluateJavaScript_completionHandler(&NSString::from_str(js), None)
        };
    }

    /// Stops the page, drops the message handler and delegates and takes the view out of its
    /// superview, so the web view and its content process can go.
    pub fn destroy(self) {
        *self.delegate.ivars().on_message.borrow_mut() = None;
        // SAFETY: undoes the registrations made in `new`, on the main thread.
        unsafe {
            self.view.stopLoading();
            self.view
                .configuration()
                .userContentController()
                .removeScriptMessageHandlerForName(&NSString::from_str(HANDLER));
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            self.view.removeFromSuperview();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn root() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for f in [
            "index.html",
            "a.css",
            "a.js",
            "i.svg",
            "i.png",
            "notes.txt",
            "x.wasm",
        ] {
            fs::write(dir.path().join(f), f).unwrap();
        }
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/p.html"), "p").unwrap();
        dir
    }

    fn ok(r: &Path, url: &str) -> Option<&'static str> {
        resolve(r, "welcome", url).map(|(_, m)| m)
    }

    #[test]
    fn serves_allowed_types_and_index() {
        let d = root();
        let r = d.path();
        assert_eq!(ok(r, "onyx://welcome/"), Some("text/html; charset=utf-8"));
        assert_eq!(
            ok(r, "onyx://welcome/a.css"),
            Some("text/css; charset=utf-8")
        );
        assert_eq!(
            ok(r, "onyx://welcome/a.js"),
            Some("text/javascript; charset=utf-8")
        );
        assert_eq!(ok(r, "onyx://welcome/i.svg"), Some("image/svg+xml"));
        assert_eq!(ok(r, "onyx://welcome/i.png"), Some("image/png"));
        assert!(ok(r, "onyx://welcome/sub/p.html").is_some());
        assert!(ok(r, "onyx://welcome/a.js?v=1#x").is_some());
        assert!(CSP.contains("connect-src 'none'") && CSP.contains("frame-ancestors 'none'"));
    }

    #[test]
    fn rejects_traversal_and_other_hosts() {
        let d = root();
        let inner = d.path().join("sub");
        fs::write(d.path().join("secret.html"), "s").unwrap();
        for url in [
            "onyx://welcome/../secret.html",
            "onyx://welcome/%2e%2e/secret.html",
            "onyx://welcome/%2E%2E%2Fsecret.html",
            "onyx://welcome/..%5csecret.html",
            "onyx://welcome/%00.html",
            "onyx://other/p.html",
            "onyx://welcome:8080/p.html",
            "https://welcome/p.html",
            "file:///etc/hosts",
        ] {
            assert_eq!(resolve(&inner, "welcome", url), None, "{url}");
        }
    }

    #[test]
    fn rejects_non_allowed_extensions_and_missing_files() {
        let d = root();
        for url in [
            "onyx://welcome/notes.txt",
            "onyx://welcome/x.wasm",
            "onyx://welcome/missing.html",
            "onyx://welcome/sub",
        ] {
            assert_eq!(ok(d.path(), url), None, "{url}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_leaving_root() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("x.html"), "x").unwrap();
        let d = root();
        std::os::unix::fs::symlink(outside.path().join("x.html"), d.path().join("link.html"))
            .unwrap();
        assert_eq!(ok(d.path(), "onyx://welcome/link.html"), None);
    }

    #[test]
    fn origin_check_matches_only_this_host() {
        let u = |s: &str| NSURL::URLWithString(&NSString::from_str(s));
        assert!(on_origin(
            u("onyx://welcome/index.html").as_deref(),
            "welcome"
        ));
        assert!(!on_origin(u("onyx://other/").as_deref(), "welcome"));
        assert!(!on_origin(u("http://127.0.0.1:9/").as_deref(), "welcome"));
        assert!(!on_origin(u("about:blank").as_deref(), "welcome"));
        assert!(!on_origin(None, "welcome"));
    }
}
