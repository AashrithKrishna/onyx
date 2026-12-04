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
