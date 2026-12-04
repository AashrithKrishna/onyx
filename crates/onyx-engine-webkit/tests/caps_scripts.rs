//! Tweak user scripts and the message handler on real web views, on the main thread.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use objc2::MainThreadOnly;
use onyx_engine_webkit::{ScriptWorld, UserScriptSpec, WebKitPage};
use support::*;

fn spec(id: &str, source: &str, world: ScriptWorld, at_start: bool, main: bool) -> UserScriptSpec {
    UserScriptSpec {
        id: id.into(),
        source: source.into(),
        world,
        at_start,
        main_frame_only: main,
    }
}

fn page_at(
    body: &'static str,
) -> (
    LocalServer,
    WebKitPage,
    Rc<RefCell<Vec<onyx_engine::PageEvent>>>,
) {
    let s = LocalServer::new(move |p| {
        if p == "/sub" {
            html("<p>frame</p>")
        } else {
            html(body)
        }
    });
    let page = WebKitPage::new(main_thread());
    let events = record(&page);
    (s, page, events)
}

fn style_injection_applies_at_document_start() {
    let (s, page, ev) = page_at(
        "<head><script>window.seen=getComputedStyle(document.documentElement).color</script></head>x",
    );
    let css = "html{color:rgb(1,2,3)}";
    let js = format!(
        "const s=document.createElement('style');s.textContent={};document.documentElement.appendChild(s);",
        serde_json::to_string(css).unwrap()
    );
    page.tweak_scripts().set(&[spec(
        "s",
        &js,
        ScriptWorld::Isolated("T".into()),
        true,
        true,
    )]);
    assert!(load_and_wait(&page, &ev, &s.url("/")));
    assert_eq!(eval(&page, "window.seen").as_deref(), Some("rgb(1, 2, 3)"));
}

fn script_runs_in_isolated_world_and_not_page_world() {
    let (s, page, ev) = page_at("<p>x</p>");
    page.tweak_scripts().set(&[spec(
        "i",
        "window.iso = 'yes';",
        ScriptWorld::Isolated("OnyxBoostScript".into()),
        false,
        true,
    )]);
    assert!(load_and_wait(&page, &ev, &s.url("/")));
    assert_eq!(
        eval(&page, "typeof window.iso").as_deref(),
        Some("undefined")
    );
    let out: Rc<RefCell<Option<Option<String>>>> = Rc::default();
    let o = out.clone();
    page.eval_in_world(
        "typeof window.iso",
        Some("OnyxBoostScript"),
        Box::new(move |r| *o.borrow_mut() = Some(r)),
    );
    assert!(pump_until(10, || out.borrow().is_some()));
    assert_eq!(out.borrow().clone().flatten().as_deref(), Some("string"));
}

fn replace_removes_only_tweak_scripts() {
    let (s, page, ev) = page_at("<p>x</p>");
    // A stand-in for a script some other feature installed.
    // SAFETY: test code on the main thread.
    unsafe {
        use objc2_foundation::NSString;
        use objc2_web_kit::{WKUserScript, WKUserScriptInjectionTime};
        let other = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(main_thread()),
            &NSString::from_str("window.other = 1;"),
            WKUserScriptInjectionTime::AtDocumentStart,
            true,
        );
        page.web_view()
            .configuration()
            .userContentController()
            .addUserScript(&other);
    }
    let table = page.tweak_scripts();
    table.set(&[spec("a", "window.mine = 1;", ScriptWorld::Page, true, true)]);
    assert!(load_and_wait(&page, &ev, &s.url("/")));
    assert_eq!(eval(&page, "typeof window.mine").as_deref(), Some("number"));
    table.set(&[]);
    assert!(table.ids().is_empty());
    assert!(load_and_wait(&page, &ev, &s.url("/")));
    assert_eq!(
        eval(&page, "typeof window.mine").as_deref(),
        Some("undefined")
    );
    assert_eq!(
        eval(&page, "typeof window.other").as_deref(),
        Some("number")
    );
}

/// Messages that reach the app from `body`'s page when the script posts `post`.
fn heard(post: &str, filter: bool) -> Vec<String> {
    let (s, page, ev) = page_at("<iframe src=/sub></iframe>");
    let got: Rc<RefCell<Vec<String>>> = Rc::default();
    let g = got.clone();
    page.install_message_handler(
        "onyxTweaks",
        "OnyxBoostPicker",
        Rc::new(move |_| filter),
        Rc::new(move |b| g.borrow_mut().push(b)),
    );
    // Every frame posts once, so the subframe's message is the one that must be dropped.
    let src = format!(
        "addEventListener('load',()=>window.webkit.messageHandlers.onyxTweaks.postMessage({post}));"
    );
    page.tweak_scripts().set(&[spec(
        "p",
        &src,
        ScriptWorld::Isolated("OnyxBoostPicker".into()),
        false,
        false,
    )]);
    assert!(load_and_wait(&page, &ev, &s.url("/")));
    pump_for(800);
    got.take()
}

fn handler_accepts_pick_from_matching_main_frame_only() {
    // Two frames post; only the main frame's message arrives.
    let got = heard(
        "JSON.stringify({type:'pick', top: window===window.top})",
        true,
    );
    assert_eq!(got, [r#"{"type":"pick","top":true}"#]);
}

fn handler_ignores_other_host_message() {
    assert!(heard("'x'", false).is_empty());
}

fn handler_ignores_malformed_message() {
    assert!(heard("{type: 'pick'}", true).is_empty());
}

fn main() {
    run(
        "caps_scripts",
        &[
            (
                "style_injection_applies_at_document_start",
                style_injection_applies_at_document_start,
            ),
            (
                "script_runs_in_isolated_world_and_not_page_world",
                script_runs_in_isolated_world_and_not_page_world,
            ),
            (
                "replace_removes_only_tweak_scripts",
                replace_removes_only_tweak_scripts,
            ),
            (
                "handler_accepts_pick_from_matching_main_frame_only",
                handler_accepts_pick_from_matching_main_frame_only,
            ),
            (
                "handler_ignores_other_host_message",
                handler_ignores_other_host_message,
            ),
            (
                "handler_ignores_malformed_message",
                handler_ignores_malformed_message,
            ),
        ],
    );
}
