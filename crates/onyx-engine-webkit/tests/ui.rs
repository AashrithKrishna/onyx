//! The page's own UI: JavaScript dialogs and `<a download>`, on a real WKWebView, main thread.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use onyx_engine::{JsDialog, JsDialogKind, PageHost, PageView};
use onyx_engine_webkit::WebKitPage;
use support::*;

/// Answers dialogs from a queue; `None` entries drop the reply unanswered.
#[derive(Default)]
struct Dialogs {
    answers: RefCell<Vec<Option<Option<String>>>>,
    seen: RefCell<Vec<JsDialog>>,
}

impl PageHost for Dialogs {
    fn js_dialog(&self, req: JsDialog, reply: Box<dyn FnOnce(Option<String>)>) {
        self.seen.borrow_mut().push(req);
        match self.answers.borrow_mut().remove(0) {
            Some(a) => reply(a),
            None => drop(reply),
        }
    }
}

fn page_with(host: Rc<dyn PageHost>) -> (WebKitPage, LocalServer) {
    let s = LocalServer::new(|_| html("<a id=a download href=\"/f.txt\">save</a>"));
    let page = WebKitPage::new(main_thread());
    page.set_host(host);
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    (page, s)
}

fn answered(answers: Vec<Option<Option<String>>>, js: &str) -> (Option<String>, Rc<Dialogs>) {
    let host = Rc::new(Dialogs {
        answers: RefCell::new(answers),
        ..Dialogs::default()
    });
    let (page, _s) = page_with(host.clone());
    (eval(&page, js), host)
}

fn confirm_follows_the_host() {
    let (r, host) = answered(vec![Some(Some(String::new()))], "String(confirm('sure?'))");
    assert_eq!(r.as_deref(), Some("true"));
    let seen = host.seen.borrow();
    assert_eq!(seen[0].message, "sure?");
    assert_eq!(seen[0].kind, JsDialogKind::Confirm);
    assert_eq!(seen[0].origin, "127.0.0.1");
    let (r, _) = answered(vec![Some(None)], "String(confirm('sure?'))");
    assert_eq!(r.as_deref(), Some("false"));
}

fn prompt_returns_the_text_or_null() {
    let (r, host) = answered(
        vec![Some(Some("typed".into()))],
        "String(prompt('name?', 'dflt'))",
    );
    assert_eq!(r.as_deref(), Some("typed"));
    assert_eq!(
        host.seen.borrow()[0].kind,
        JsDialogKind::Prompt {
            default: "dflt".into()
        }
    );
    let (r, _) = answered(vec![Some(None)], "String(prompt('name?'))");
    assert_eq!(r.as_deref(), Some("null"));
}

fn alert_returns_to_the_page() {
    let (r, host) = answered(vec![Some(Some(String::new()))], "alert('hi'); 'after'");
    assert_eq!(r.as_deref(), Some("after"));
    assert_eq!(host.seen.borrow()[0].kind, JsDialogKind::Alert);
}

fn dropped_dialog_reply_still_answers_webkit() {
    // Before the guard WebKit aborted here ("completion handler was not called").
    let (r, _) = answered(vec![None], "String(confirm('sure?'))");
    assert_eq!(r.as_deref(), Some("false"));
    let (r, _) = answered(vec![None], "alert('hi'); 'after'");
    assert_eq!(r.as_deref(), Some("after"));
}

fn dialogs_without_a_host_are_dismissed() {
    let s = LocalServer::new(|_| html("ok"));
    let page = WebKitPage::new(main_thread());
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    assert_eq!(
        eval(&page, "String(confirm('x'))").as_deref(),
        Some("false")
    );
}

fn download_attribute_becomes_a_download() {
    let host = Rc::new(TestHost::default());
    let (page, _s) = page_with(host.clone());
    eval(&page, "document.getElementById('a').click(); 'clicked'");
    assert!(pump_until(15, || !host.downloads.borrow().is_empty()));
    assert!(host.downloads.borrow()[0].url.path().ends_with("/f.txt"));
}

fn main() {
    run(
        "ui",
        &[
            ("confirm_follows_the_host", confirm_follows_the_host),
            (
                "prompt_returns_the_text_or_null",
                prompt_returns_the_text_or_null,
            ),
            ("alert_returns_to_the_page", alert_returns_to_the_page),
            (
                "dropped_dialog_reply_still_answers_webkit",
                dropped_dialog_reply_still_answers_webkit,
            ),
            (
                "dialogs_without_a_host_are_dismissed",
                dialogs_without_a_host_are_dismissed,
            ),
            (
                "download_attribute_becomes_a_download",
                download_attribute_becomes_a_download,
            ),
        ],
    );
}
