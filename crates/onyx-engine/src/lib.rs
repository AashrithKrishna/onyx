//! Engine-neutral page interface. No platform code lives here.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

pub mod caps;
pub mod link;
use link::LinkRouter;
use url::Url;

mod web_fonts;
pub use web_fonts::WebFonts;

/// Something a page reports to its host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageEvent {
    UrlChanged(url::Url),
    TitleChanged(String),
    LoadStarted,
    LoadFinished,
    LoadFailed {
        url: Option<url::Url>,
        reason: String,
    },
    CanGoBackChanged(bool),
    CanGoForwardChanged(bool),
    /// The page drew its first content (or finished loading without any).
    FirstPaint,
    /// A form on the page has input that hasn't been submitted.
    FormDirty(bool),
    /// The page's `<link rel=icon>` elements, as a JSON array of `{href, rel, sizes, type}`.
    IconLinks(String),
    /// The pointer is over a link (its address) or left it (`None`): for the link status bar.
    LinkHover(Option<String>),
    /// A link with `target=_blank` or `window.open` asked for a new tab. The host opens it.
    OpenRequested {
        url: url::Url,
    },
    /// A link with `target=_blank` or `window.open` got a real new page (see `real popups` in
    /// the WebKit adapter): the host takes it with `take_popup(token)` and shows it as a tab or a
    /// small window. Nothing taking it means the request is dropped.
    PopupOpened {
        token: u64,
    },
    /// The page called `window.close()`: the host closes its tab or window.
    CloseRequested,
    /// A link for another app (`mailto:`, `zoommtg:`, `slack:`...). WebKit can't load it, so
    /// the host hands it to macOS. `clicked` is true when the person clicked it, false when the
    /// page asked by itself (then the host asks first).
    OpenExternal {
        url: url::Url,
        clicked: bool,
    },
    /// The main frame's response is a PDF and the page was told to hand those over
    /// (`WebKitPage::set_pdf_handoff`): the navigation was cancelled, and the host shows the
    /// document itself.
    OpenPdf {
        url: url::Url,
    },
    /// The main frame's response is a Word document (`.docx` or `.doc`) and the page was told to
    /// hand those over (`WebKitPage::set_word_handoff`): the navigation was cancelled, and the
    /// host opens it the way the person chose.
    OpenWord {
        url: url::Url,
    },
    /// The server's certificate was refused. The host shows its interstitial instead of the page.
    CertificateError {
        url: url::Url,
        kind: CertErrorKind,
    },
    /// Text blocks that stayed on screen long enough to read while the user was there. `url` is
    /// the page's address when they were read (it can change without a load); the page is
    /// untrusted, so the host must check it is the tab's own origin before using it.
    ReadPassages {
        url: url::Url,
        passages: Vec<ReadPassage>,
    },
}

/// One block of text the user read, as the page script saw it (already bounded by the engine).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadPassage {
    pub text: String,
    /// The nearest heading above it.
    pub heading: Option<String>,
    /// How long it was on screen while the user was active, in milliseconds.
    pub ms: u32,
}

/// How a navigation started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavKind {
    LinkClicked,
    Reload,
    BackForward,
    FormSubmit,
    Other,
}

/// A navigation the engine is about to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavRequest {
    pub url: Url,
    pub source: Option<Url>,
    pub main_frame: bool,
    pub kind: NavKind,
}

/// The host's answer to a navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavDecision {
    Allow,
    Cancel,
    /// Cancel this request and load the URL instead.
    Load(Url),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaKind {
    Camera,
    Microphone,
    CameraAndMicrophone,
}

/// A page asking for the camera or microphone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaRequest {
    pub origin_host: String,
    pub top: Option<Url>,
    pub kind: MediaKind,
}

/// A site's autoplay policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Autoplay {
    #[default]
    AllowAll,
    StopMediaWithSound,
    Never,
}

/// A response the engine wants to save to disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    pub url: Url,
    pub suggested_filename: String,
    pub mime: Option<String>,
    pub expected_len: Option<u64>,
    pub clicked: bool,
    /// What another download manager needs to fetch the same file as the page did.
    pub context: DownloadContext,
}

/// The request around a download: filled by the engine, empty in tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadContext {
    /// The HTTP method; empty means GET.
    pub method: String,
    pub referrer: Option<String>,
    /// The page the download started from.
    pub page_url: Option<Url>,
    /// The address after redirects, when it differs from `url`.
    pub final_url: Option<Url>,
    pub user_agent: Option<String>,
    /// The `Cookie` header the tab's data store holds for `url` (and for `final_url`).
    pub cookies: Option<String>,
    pub final_url_cookies: Option<String>,
    /// Option was held on the click that started it.
    pub option_click: bool,
}

impl DownloadContext {
    pub fn is_get(&self) -> bool {
        self.method.is_empty() || self.method.eq_ignore_ascii_case("GET")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadAnswer {
    Save(PathBuf),
    Cancel,
}

/// A page's file input asking for files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilePick {
    pub multiple: bool,
    pub directories: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsDialogKind {
    Alert,
    Confirm,
    Prompt { default: String },
}

/// A page's `alert`, `confirm` or `prompt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsDialog {
    pub origin: String,
    pub message: String,
    pub kind: JsDialogKind,
}

/// Why a server certificate was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertErrorKind {
    Untrusted,
    UnknownRoot,
    Expired,
    NotYetValid,
}

/// The app side of a page: the engine asks, the host decides. Every default is the safe answer.
pub trait PageHost {
    fn decide_navigation(&self, _req: &NavRequest) -> NavDecision {
        NavDecision::Allow
    }
    fn exempt_from_blocking(&self, _url: &Url) -> bool {
        false
    }
    /// Whether this page opens in the lighter mode (no JIT, less memory, slower scripts).
    fn lighter(&self, _url: &Url) -> bool {
        false
    }
    fn cosmetic_script(&self, _url: &Url, reply: Box<dyn FnOnce(Option<String>)>) {
        reply(None)
    }
    fn media_capture(&self, _req: MediaRequest, reply: Box<dyn FnOnce(bool)>) {
        reply(false)
    }
    fn autoplay(&self, _url: &Url) -> Autoplay {
        Autoplay::AllowAll
    }
    fn cert_exception(&self, _host: &str, _port: u16) -> bool {
        false
    }
    fn note_hsts(&self, _host: &str, _header: &str) {}
    fn download(&self, _req: DownloadRequest, reply: Box<dyn FnOnce(DownloadAnswer)>) {
        reply(DownloadAnswer::Cancel)
    }
    fn download_finished(&self, _path: &Path, _result: Result<(), String>) {}
    /// The files the user picked for a file input, or `None` for cancel.
    fn pick_files(&self, _req: FilePick, reply: Box<dyn FnOnce(Option<Vec<PathBuf>>)>) {
        reply(None)
    }
    /// Answers a JavaScript dialog: `None` is Cancel, `Some(text)` is OK (the text matters only
    /// for a prompt). The default dismisses it.
    fn js_dialog(&self, _req: JsDialog, reply: Box<dyn FnOnce(Option<String>)>) {
        reply(None)
    }
}

/// True for a scheme the browser itself can't show, which belongs to another app.
pub fn is_external_scheme(scheme: &str) -> bool {
    !matches!(
        scheme,
        "http"
            | "https"
            | "file"
            | "about"
            | "data"
            | "blob"
            | "javascript"
            | "ws"
            | "wss"
            | "onyx"
    )
}

/// One web page view, backed by some engine.
pub trait PageView {
    fn load(&self, url: &url::Url);
    fn go_back(&self);
    fn go_forward(&self);
    fn reload(&self);
    fn current_url(&self) -> Option<url::Url>;
    fn set_event_sink(&self, sink: Box<dyn Fn(PageEvent)>);
    /// Gives the page its host. The default ignores it (an engine without the hooks yet).
    fn set_host(&self, _host: Rc<dyn PageHost>) {}
    /// Gives the page its link router (modifier clicks, Onyx's context-menu items). The default
    /// ignores it.
    fn set_link_router(&self, _router: Rc<dyn LinkRouter>) {}
    /// The page's visible text for the history index, at most 50 KB, or `None` for a page with
    /// a password field, a document that is not HTML, or an empty body. The default has none.
    fn page_text(&self, done: Box<dyn FnOnce(Option<String>)>) {
        done(None)
    }
    /// The site's own name (`og:site_name`, else `application-name`) from the page's `<meta>`
    /// tags, or `None` when it has neither. The default has none.
    fn site_name(&self, done: Box<dyn FnOnce(Option<String>)>) {
        done(None)
    }
    /// The fonts for text the page does not style itself. The default ignores them.
    fn set_web_fonts(&self, _fonts: &WebFonts) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_links_are_external_and_web_links_are_not() {
        for s in [
            "mailto",
            "tel",
            "zoommtg",
            "slack",
            "facetime",
            "itms-apps",
            "msteams",
        ] {
            assert!(is_external_scheme(s), "{s}");
        }
        for s in [
            "http",
            "https",
            "file",
            "about",
            "data",
            "blob",
            "javascript",
            "onyx",
        ] {
            assert!(!is_external_scheme(s), "{s}");
        }
    }
    use std::cell::Cell;

    struct Plain;
    impl PageHost for Plain {}

    struct Stub;
    impl PageView for Stub {
        fn load(&self, _: &url::Url) {}
        fn go_back(&self) {}
        fn go_forward(&self) {}
        fn reload(&self) {}
        fn current_url(&self) -> Option<url::Url> {
            None
        }
        fn set_event_sink(&self, _: Box<dyn Fn(PageEvent)>) {}
    }

    #[test]
    fn page_view_default_set_web_fonts_is_noop() {
        Stub.set_web_fonts(&WebFonts::default());
    }

    #[test]
    fn host_defaults_are_safe() {
        let h = Plain;
        let url = Url::parse("https://example.com/").unwrap();
        let req = NavRequest {
            url: url.clone(),
            source: None,
            main_frame: true,
            kind: NavKind::LinkClicked,
        };
        assert_eq!(h.decide_navigation(&req), NavDecision::Allow);
        assert!(!h.exempt_from_blocking(&url));
        assert!(!h.cert_exception("example.com", 443));
        assert_eq!(h.autoplay(&url), Autoplay::AllowAll);

        let media = Rc::new(Cell::new(None));
        let m = media.clone();
        h.media_capture(
            MediaRequest {
                origin_host: "example.com".into(),
                top: None,
                kind: MediaKind::Camera,
            },
            Box::new(move |b| m.set(Some(b))),
        );
        assert_eq!(media.get(), Some(false));

        let dl = Rc::new(Cell::new(None));
        let d = dl.clone();
        h.download(
            DownloadRequest {
                url: url.clone(),
                suggested_filename: "a.txt".into(),
                mime: None,
                expected_len: None,
                clicked: true,
                context: Default::default(),
            },
            Box::new(move |a| d.set(Some(a == DownloadAnswer::Cancel))),
        );
        assert_eq!(dl.get(), Some(true));

        let script = Rc::new(Cell::new(Some(true)));
        let s = script.clone();
        h.cosmetic_script(&url, Box::new(move |o| s.set(Some(o.is_some()))));
        assert_eq!(script.get(), Some(false));

        let picked = Rc::new(Cell::new(Some(true)));
        let p = picked.clone();
        h.pick_files(
            FilePick {
                multiple: true,
                directories: false,
            },
            Box::new(move |f| p.set(Some(f.is_some()))),
        );
        assert_eq!(picked.get(), Some(false));
    }

    #[test]
    fn autoplay_serialises_camel_case() {
        assert_eq!(
            serde_json::to_string(&Autoplay::StopMediaWithSound).unwrap(),
            "\"stopMediaWithSound\""
        );
    }
}
