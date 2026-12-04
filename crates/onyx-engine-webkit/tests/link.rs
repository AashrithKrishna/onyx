//! The link router on a real WKWebView, on the main thread.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use onyx_engine::link::{ContextAction, LinkClick, LinkDecision, LinkRouter};
use onyx_engine::{PageHost, PageView};
use onyx_engine_webkit::WebKitPage;
use support::*;

struct Plain;
impl PageHost for Plain {}

#[derive(Default)]
struct Recorder {
    answer: Option<LinkDecision>,
    clicks: RefCell<Vec<LinkClick>>,
}

impl LinkRouter for Recorder {
    fn route(&self, click: &LinkClick) -> LinkDecision {
        self.clicks.borrow_mut().push(click.clone());
        self.answer.unwrap_or(LinkDecision::Default)
    }
    fn context(&self, _action: ContextAction) {}
}

/// Loads a page with a link to `/b`, clicks it with `init` as the MouseEvent options.
fn click(answer: LinkDecision, init: &str) -> (Rc<Recorder>, LocalServer) {
    let s = LocalServer::new(|p| {
        if p == "/" {
            html("<a id=l href=/b>go</a>")
        } else {
            html("<title>b</title>")
        }
    });
    let page = WebKitPage::new(main_thread());
    page.set_host(Rc::new(Plain));
    let router = Rc::new(Recorder {
        answer: Some(answer),
        ..Recorder::default()
    });
    page.set_link_router(router.clone());
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    eval(
        &page,
        &format!(
            "document.getElementById('l').dispatchEvent(new MouseEvent('click', {{bubbles: true, cancelable: true, {init}}})); 'ok'"
        ),
    );
    pump_until(5, || !router.clicks.borrow().is_empty());
    pump_for(500);
    (router, s)
}

fn link_click_reaches_router_and_handled_cancels() {
    let (router, s) = click(LinkDecision::Handled, "altKey: true");
    let clicks = router.clicks.borrow();
    assert_eq!(clicks.len(), 1);
    assert_eq!(clicks[0].url.path(), "/b");
    // WebKit takes modifier flags from the real input event, not a script's MouseEvent, so the
    // flag mapping is covered by `link_router`'s unit tests.
    assert_eq!(clicks[0].source.as_ref().map(|u| u.path()), Some("/"));
    assert!(!s.requested("/b"), "a handled click cancels the navigation");
}

fn unmodified_click_passes_when_router_says_default() {
    let (router, s) = click(LinkDecision::Default, "");
    assert_eq!(router.clicks.borrow().len(), 1);
    assert!(pump_until(5, || s.requested("/b")));
}

fn main() {
    run(
        "link",
        &[
            (
                "link_click_reaches_router_and_handled_cancels",
                link_click_reaches_router_and_handled_cancels,
            ),
            (
                "unmodified_click_passes_when_router_says_default",
                unmodified_click_passes_when_router_says_default,
            ),
        ],
    );
}
