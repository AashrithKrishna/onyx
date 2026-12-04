//! Spike: can a WKWebView get FairPlay (EME) key-system access?
#![allow(clippy::all, unused)]

use std::process::exit;
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::runtime::AnyObject;
use objc2_app_kit::*;
use objc2_foundation::*;
use onyx_engine::PageView;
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
    // EME needs a secure origin, so use a real https page rather than about:blank.
    page.load(&url::Url::parse("https://example.com/").unwrap());

    let state = MainOnly((page.clone(), window));
    DispatchQueue::main()
        .after(
            DispatchTime::try_from(Duration::from_secs(5)).unwrap(),
            move || {
                let (page, _window) = state.get();
                let h = RcBlock::new(|res: *mut AnyObject, err: *mut NSError| {
                    if let Some(e) = unsafe { err.as_ref() } {
                        println!("RESULT: FAIL js error: {}", e.localizedDescription());
                        exit(1);
                    }
                    // The promise result comes back as an NSString.
                    let s = unsafe { res.as_ref() }
                        .and_then(|o| o.downcast_ref::<NSString>())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "<no value>".into());
                    let pass = s.starts_with("resolved");
                    println!(
                        "RESULT: {} fps requestMediaKeySystemAccess -> {s}",
                        if pass { "PASS" } else { "FAIL" }
                    );
                    println!(
                        "netflix /watch/80018499: manual, not run (needs a signed-in account)"
                    );
                    exit(if pass { 0 } else { 1 });
                });
                unsafe {
                    page.web_view()
                        .callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                            &NSString::from_str(&format!("return await {JS};")),
                            None,
                            None,
                            &objc2_web_kit::WKContentWorld::pageWorld(mtm_static()),
                            Some(&h),
                        );
                }
            },
        )
        .unwrap();
    app.run();
}

fn mtm_static() -> MainThreadMarker {
    MainThreadMarker::new().unwrap()
}
