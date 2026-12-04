//! Navigation policy on a real WKWebView, on the main thread.

mod support;

use std::rc::Rc;

use onyx_engine::{PageEvent, PageHost, PageView};
use onyx_engine_webkit::WebKitPage;
use support::*;

struct Plain;
impl PageHost for Plain {}

fn plain_page_still_loads_with_scaffold() {
    let mtm = main_thread();
    let server = LocalServer::new(|_| html("<title>hi</title>hello"));
    let page = WebKitPage::new(mtm);
    page.set_host(Rc::new(Plain));
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &server.url("/")));
    assert!(server.requested("/"));
    assert!(
        !events
            .borrow()
            .iter()
            .any(|e| matches!(e, PageEvent::LoadFailed { .. }))
    );
}

fn main() {
    run(
        "policy",
        &[(
            "plain_page_still_loads_with_scaffold",
            plain_page_still_loads_with_scaffold,
        )],
    );
}
