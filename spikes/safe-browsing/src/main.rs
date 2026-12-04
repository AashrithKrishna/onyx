//! Spike: does WebKit show its Safe Browsing interstitial for a known phishing test page?
#![allow(clippy::all, unused)]

use std::cell::RefCell;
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

fn find_warning(view: &NSView, out: &mut Vec<String>) {
    let name = view.class().name().to_string_lossy().into_owned();
    if name.contains("Warning") || name.contains("SafeBrowsing") {
        out.push(name);
    }
    for sub in view.subviews().iter() {
        find_warning(&sub, out);
    }
}

fn png(rep: &NSBitmapImageRep) -> Option<Retained<NSData>> {
    unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "docs/spikes".into());
    std::fs::create_dir_all(&out_dir).expect("create output dir");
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

    let events = Rc::new(RefCell::new(Vec::<String>::new()));
    let ev = events.clone();
    page.set_event_sink(Box::new(move |e| {
        println!("event: {e:?}");
        if let PageEvent::LoadFailed { reason, .. } = &e {
            ev.borrow_mut().push(reason.clone());
        }
    }));
    page.load(&url::Url::parse("https://testsafebrowsing.appspot.com/s/phishing.html").unwrap());

    let state = MainOnly((page.clone(), window, events, out_dir));
    DispatchQueue::main()
        .after(
            DispatchTime::try_from(Duration::from_secs(15)).unwrap(),
            move || {
                let (page, window, events, out_dir) = state.get();
                let mut warn = Vec::new();
                let root = window.contentView().unwrap();
                find_warning(&root, &mut warn);
                let failures = events.borrow().clone();
                // Whole-view capture includes the native overlay subviews.
                let bounds = root.bounds();
                if let Some(rep) = root.bitmapImageRepForCachingDisplayInRect(bounds) {
                    root.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
                    let ok = png(&rep).is_some_and(|d| {
                        d.writeToFile_atomically(
                            &NSString::from_str(&format!("{out_dir}/safe-browsing.png")),
                            true,
                        )
                    });
                    if !ok {
                        println!("RESULT: FAIL could not write {out_dir}/safe-browsing.png");
                        exit(1);
                    }
                }
                // The plan's takeSnapshot, kept for comparison (it may not include the overlay).
                let out2 = format!("{out_dir}/safe-browsing-takesnapshot.png");
                let h = RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
                    let mut wrote2 = false;
                    if let Some(img) = unsafe { img.as_ref() } {
                        if let Some(t) = unsafe { img.TIFFRepresentation() } {
                            if let Some(rep) = unsafe { NSBitmapImageRep::imageRepWithData(&t) } {
                                if let Some(d) = png(&rep) {
                                    wrote2 =
                                        d.writeToFile_atomically(&NSString::from_str(&out2), true);
                                }
                            }
                        }
                    }
                    // The takeSnapshot image is only comparison evidence; a failed write is reported, not fatal.
                    println!("takeSnapshot png written: {wrote2}");
                    let pass = !warn.is_empty();
                    println!(
                        "RESULT: {} warning_views={:?} load_failures={:?}",
                        if pass { "PASS" } else { "FAIL" },
                        warn,
                        failures
                    );
                    exit(if pass { 0 } else { 1 });
                });
                unsafe {
                    page.web_view()
                        .takeSnapshotWithConfiguration_completionHandler(None, &h)
                };
            },
        )
        .unwrap();
    app.run();
}
