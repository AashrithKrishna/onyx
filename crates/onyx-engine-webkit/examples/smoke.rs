//! Smoke test: load `argv[1]`, print each `PageEvent`, exit 0 on load
//! finished, 3 on load failed, 4 after a 15 s timeout.

use std::process::exit;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::WebKitPage;

fn main() {
    let arg = std::env::args().nth(1).expect("usage: smoke <url>");
    let url = url::Url::parse(&arg).expect("invalid url");
    let mtm = MainThreadMarker::new().expect("must run on the main thread");

    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let page = WebKitPage::new(mtm);
    // A window keeps the web view in a real view hierarchy, as in the app.
    // SAFETY: standard NSWindow initialiser on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the window is owned by `main`, which never returns normally.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setContentView(Some(&page.ns_view()));

    page.set_event_sink(Box::new(|event| {
        match &event {
            PageEvent::UrlChanged(u) => println!("UrlChanged({u})"),
            _ => println!("{event:?}"),
        }
        match event {
            PageEvent::LoadFinished => exit(0),
            PageEvent::LoadFailed { .. } => exit(3),
            _ => {}
        }
    }));
    page.load(&url);

    DispatchQueue::main()
        .after(
            DispatchTime::try_from(Duration::from_secs(15)).unwrap(),
            || {
                eprintln!("timeout");
                exit(4);
            },
        )
        .expect("schedule timeout");

    app.run();
}
