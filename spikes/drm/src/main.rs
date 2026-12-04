//! Spike: can a WKWebView get FairPlay (EME) key-system access?
#![allow(clippy::all, unused)]

use std::cell::Cell;
use std::process::exit;
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::WKContentWorld;
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::WebKitPage;

struct MainOnly<T>(T);
// SAFETY: only ever touched from the main queue / main thread.
unsafe impl<T> Send for MainOnly<T> {}
impl<T> MainOnly<T> {
    fn get(self) -> T {
        self.0
    }
}

const JS: &str = r#"
(async () => {
  try {
    const a = await navigator.requestMediaKeySystemAccess('com.apple.fps', [{
      initDataTypes: ['sinf'],
      videoCapabilities: [{ contentType: 'video/mp4;codecs="avc1.42E01E"' }] }]);
    return 'resolved:' + a.keySystem;
  } catch (e) { return 'rejected:' + e.name + ':' + e.message; }
})()
"#;

fn probe(page: &WebKitPage, mtm: MainThreadMarker) {
    let h = RcBlock::new(|res: *mut AnyObject, err: *mut NSError| {
        if let Some(e) = unsafe { err.as_ref() } {
            println!("RESULT: FAIL js error: {}", e.localizedDescription());
            exit(1);
        }
        let s = unsafe { res.as_ref() }
            .and_then(|o| o.downcast_ref::<NSString>())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "<no value>".into());
        let pass = s.starts_with("resolved");
        println!(
            "RESULT: {} fps requestMediaKeySystemAccess -> {s}",
            if pass { "PASS" } else { "FAIL" }
        );
        println!("netflix /watch/80018499: manual, not run (needs a signed-in account)");
        exit(if pass { 0 } else { 1 });
    });
    unsafe {
        page.web_view()
            .callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(&format!("return await {JS};")),
                None,
                None,
                &WKContentWorld::pageWorld(mtm),
                Some(&h),
            );
    }
}

/// Poll until the page has loaded (15 s cap), then run the probe.
fn tick(page: Rc<WebKitPage>, loaded: Rc<Cell<bool>>, n: u32) {
    let mtm = MainThreadMarker::new().unwrap();
    if loaded.get() {
        probe(&page, mtm);
        return;
    }
    if n >= 30 {
        println!("RESULT: FAIL page did not finish loading in 15 s");
        exit(1);
    }
    let state = MainOnly((page, loaded));
    DispatchQueue::main()
        .after(
            DispatchTime::try_from(Duration::from_millis(500)).unwrap(),
            move || {
                let (p, l) = state.get();
                tick(p, l, n + 1);
            },
        )
        .unwrap();
}

fn main() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let page = Rc::new(WebKitPage::new(mtm));
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(900.0, 650.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setContentView(Some(&page.ns_view()));
    window.makeKeyAndOrderFront(None);

    // EME needs a secure origin, so wait for the real https page, not about:blank.
    let loaded = Rc::new(Cell::new(false));
    let l = loaded.clone();
    page.set_event_sink(Box::new(move |e| match e {
        PageEvent::LoadFinished => l.set(true),
        PageEvent::LoadFailed { reason, .. } => {
            println!("RESULT: FAIL navigation to example.com failed: {reason}");
            exit(1);
        }
        _ => {}
    }));
    page.load(&url::Url::parse("https://example.com/").unwrap());
    tick(page.clone(), loaded, 0);
    // The window must outlive the run loop.
    std::mem::forget(window);
    app.run();
}
