//! Engine-neutral page interface. No platform code lives here.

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
}

/// One web page view, backed by some engine.
pub trait PageView {
    fn load(&self, url: &url::Url);
    fn go_back(&self);
    fn go_forward(&self);
    fn reload(&self);
    fn current_url(&self) -> Option<url::Url>;
    fn set_event_sink(&self, sink: Box<dyn Fn(PageEvent)>);
}
