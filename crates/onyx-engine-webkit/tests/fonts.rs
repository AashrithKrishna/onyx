//! Main-thread WebKit test (no libtest harness): the private font selectors exist, the
//! process-wide fonts reach a new page, `set_web_fonts` reaches a loaded page after a reload,
//! and the minimum size applies. Exits 0 on success, 1 on a failed check, 4 on timeout.

use std::cell::{Cell, RefCell};
use std::process::exit;
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSError, NSString};
use onyx_engine::{PageEvent, PageView, WebFonts};
use onyx_engine_webkit::{WebKitPage, fonts};

/// Selectors a macOS release may lack; any other missing one fails the test.
const ALLOWED_MISSING: &[&str] = &["_setSerifFontFamily:", "_setSansSerifFontFamily:"];
/// Computed style says only `-webkit-standard`, so the family is checked by width: the
/// unstyled span measures the same as the one naming the expected family.
const PAGE: &str = "data:text/html,<p id=a style='font-size:6px'>x</p>\
    <span id=d>Wide mmmm iiii WWW</span><br><span id=g style='font-family:Georgia'>Wide mmmm iiii WWW</span>\
    <br><span id=v style='font-family:Verdana'>Wide mmmm iiii WWW</span>";
const PROBE: &str = "(() => { const w = id => document.getElementById(id).getBoundingClientRect().width; \
    return [w('d'), w('g'), w('v'), getComputedStyle(document.getElementById('a')).fontSize].join('|') })()";

thread_local! {
    static SLOT: RefCell<Option<Rc<WebKitPage>>> = const { RefCell::new(None) };
    static STAGE: Cell<u8> = const { Cell::new(0) };
}

fn page() -> Rc<WebKitPage> {
    SLOT.with(|p| p.borrow().clone().unwrap())
}

fn fail(msg: String) -> ! {
    eprintln!("FAILED: {msg}");
    exit(1)
}

fn probe(done: impl Fn(String) + 'static) {
    let block = RcBlock::new(move |result: *mut AnyObject, _err: *mut NSError| {
        // SAFETY: WebKit passes the script's result (an NSString here) or nil.
        let s = unsafe { result.as_ref() }
            .and_then(|o| o.downcast_ref::<NSString>())
            .map(|s| s.to_string())
            .unwrap_or_default();
        done(s);
    });
    // SAFETY: main thread; WebKit retains the block until it runs.
    unsafe {
        page()
            .web_view()
            .evaluateJavaScript_completionHandler(&NSString::from_str(PROBE), Some(&block))
    };
}

fn main() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let missing = fonts::unsupported(mtm);
    let unexpected: Vec<_> = missing
        .iter()
        .filter(|m| !ALLOWED_MISSING.contains(m))
        .collect();
    if !unexpected.is_empty() {
        fail(format!("missing font selectors: {unexpected:?}"));
    }
    println!("ok: selectors (missing and allowed: {missing:?})");

    fonts::set_current(&WebFonts {
        standard: Some("Georgia".into()),
        minimum_size: 14,
        ..WebFonts::default()
    });
    let p = Rc::new(WebKitPage::new(mtm));
    p.set_event_sink(Box::new(|e| {
        if !matches!(e, PageEvent::LoadFinished) {
            return;
        }
        probe(|got| {
            let parts: Vec<&str> = got.split('|').collect();
            let num = |i: usize| -> f64 {
                parts
                    .get(i)
                    .map_or(0.0, |s| s.trim_end_matches("px").parse().unwrap_or(0.0))
            };
            let (plain, georgia, verdana, px) = (num(0), num(1), num(2), num(3));
            let size = parts.get(3).copied().unwrap_or("");
            match STAGE.get() {
                0 => {
                    if (plain - georgia).abs() > 0.5 || (plain - verdana).abs() < 0.5 {
                        fail(format!("current fonts on a new page: {got:?}"));
                    }
                    println!("ok: current_fonts_reach_a_new_page, set_standard_font_reaches_page");
                    if px < 14.0 {
                        fail(format!("minimum size: {size:?}"));
                    }
                    println!("ok: minimum_size_applies");
                    STAGE.set(1);
                    page().set_web_fonts(&WebFonts {
                        standard: Some("Verdana".into()),
                        ..WebFonts::default()
                    });
                    page().reload();
                }
                _ => {
                    if (plain - verdana).abs() > 0.5 {
                        fail(format!("set_web_fonts on a loaded page: {got:?}"));
                    }
                    println!("ok: set_web_fonts reaches a loaded page");
                    exit(0);
                }
            }
        });
    }));
    SLOT.with(|slot| *slot.borrow_mut() = Some(p));
    page().load(&url::Url::parse(PAGE).unwrap());
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_secs(30)).unwrap(),
        || {
            eprintln!("timeout");
            exit(4);
        },
    );
    app.run();
}
