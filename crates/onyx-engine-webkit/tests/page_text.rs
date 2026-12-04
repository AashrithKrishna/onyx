//! Main-thread WebKit test (no libtest harness): `page_text` returns a plain page's words, and
//! `None` for a page with a password field and for an empty body. Exits 0 on success, 1 on a
//! failed check, 4 on timeout.

use std::cell::RefCell;
use std::process::exit;
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::WebKitPage;

/// (page body, expected text or None)
const CASES: [(&str, Option<&str>); 3] = [
    ("<p>titration of copper</p>", Some("titration of copper")),
    ("<p>sign in</p><input type=password>", None),
    ("", None),
];

thread_local! {
    static PAGE: RefCell<Option<Rc<WebKitPage>>> = const { RefCell::new(None) };
    static NEXT: RefCell<usize> = const { RefCell::new(0) };
}

fn page() -> Rc<WebKitPage> {
    PAGE.with(|p| p.borrow().clone().unwrap())
}

fn load_case(i: usize) {
    let (body, _) = CASES[i];
    page().load(&url::Url::parse(&format!("data:text/html,{body}")).unwrap());
}

fn main() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let p = Rc::new(WebKitPage::new(mtm));
    p.set_event_sink(Box::new(|e| {
        if !matches!(e, PageEvent::LoadFinished) {
            return;
        }
        let i = NEXT.with(|n| *n.borrow());
        page().page_text(Box::new(move |text| {
            let (body, want) = CASES[i];
            let got = text.as_deref().map(str::trim);
            if got == want {
                println!("ok: page_text for {body:?}");
            } else {
                eprintln!("FAILED: page_text for {body:?}: {got:?}, want {want:?}");
                exit(1);
            }
            if i + 1 == CASES.len() {
                exit(0);
            }
            NEXT.with(|n| *n.borrow_mut() = i + 1);
            load_case(i + 1);
        }));
    }));
    PAGE.with(|slot| *slot.borrow_mut() = Some(p));
    load_case(0);
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_secs(30)).unwrap(),
        || {
            eprintln!("timeout");
            exit(4);
        },
    );
    app.run();
}
