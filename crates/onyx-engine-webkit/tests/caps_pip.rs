//! Picture-in-picture picking on a real web view, on the main thread.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use onyx_engine::caps::{PagePip, Rect};
use onyx_engine_webkit::WebKitPage;
use support::*;

fn open(body: &'static str) -> (LocalServer, WebKitPage) {
    let s = LocalServer::new(move |_| html(body));
    let page = WebKitPage::new(main_thread());
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    (s, page)
}

fn rect(page: &WebKitPage) -> Option<Rect> {
    let out: Rc<RefCell<Option<Option<Rect>>>> = Rc::default();
    let o = out.clone();
    page.video_rect(Box::new(move |r| *o.borrow_mut() = Some(r)));
    assert!(pump_until(10, || out.borrow().is_some()));
    out.take().flatten()
}

fn flag(f: impl FnOnce(Box<dyn FnOnce(bool)>)) -> bool {
    let out: Rc<RefCell<Option<bool>>> = Rc::default();
    let o = out.clone();
    f(Box::new(move |v| *o.borrow_mut() = Some(v)));
    assert!(pump_until(10, || out.borrow().is_some()));
    out.take().unwrap()
}

fn pip_script_reports_false_when_no_video() {
    let (_s, page) = open("<p>no video here</p>");
    assert!(!flag(|d| page.set_pip(Some(true), false, d)));
    assert!(!flag(|d| page.is_pip(d)));
    assert_eq!(rect(&page), None);
}

fn pip_script_finds_largest_visible_video() {
    let (_s, page) = open(
        "<body style='margin:0'>\
<video width=100 height=60 style='position:absolute;left:0;top:0'></video>\
<video width=300 height=200 style='position:absolute;left:50px;top:40px'></video>\
<video width=900 height=900 style='display:none'></video>",
    );
    let r = rect(&page).expect("a video");
    assert!(
        (r.width - 300.0).abs() < 1.0 && (r.height - 200.0).abs() < 1.0,
        "{r:?}"
    );
    assert!(
        (r.x - 50.0).abs() < 1.0 && (r.y - 40.0).abs() < 1.0,
        "{r:?}"
    );
}

fn screened_refuses_a_video_that_opts_out() {
    let (_s, page) = open("<video width=300 height=200 data-no-auto-pip></video>");
    assert!(!flag(|d| page.set_pip(Some(true), true, d)));
}

fn main() {
    run(
        "caps_pip",
        &[
            (
                "pip_script_reports_false_when_no_video",
                pip_script_reports_false_when_no_video,
            ),
            (
                "pip_script_finds_largest_visible_video",
                pip_script_finds_largest_visible_video,
            ),
            (
                "screened_refuses_a_video_that_opts_out",
                screened_refuses_a_video_that_opts_out,
            ),
        ],
    );
}
