//! Main-thread WebKit test (no libtest harness): history state survives into a fresh page,
//! snapshots are ~700 px JPEGs, the page script reports first paint, and the WebContent PID
//! has a footprint. Exits 0 on success, 1 on a failed check, 4 on timeout.

use std::cell::{Cell, RefCell};
use std::process::exit;
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBitmapImageRep, NSWindow,
    NSWindowStyleMask,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::{InactivePolicy, WebKitPage, memory};

fn check(ok: bool, what: &str) {
    if ok {
        println!("ok: {what}");
    } else {
        eprintln!("FAILED: {what}");
        exit(1);
    }
}

fn url(body: &str) -> url::Url {
    url::Url::parse(&format!(
        "data:text/html,<title>{body}</title><h1>{body}</h1>"
    ))
    .unwrap()
}

thread_local! {
    static PAGES: RefCell<Vec<Rc<WebKitPage>>> = const { RefCell::new(Vec::new()) };
    static WINDOW: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
    static PAINTED: Cell<bool> = const { Cell::new(false) };
}

fn first_page() -> Rc<WebKitPage> {
    PAGES.with(|v| v.borrow()[0].clone())
}

fn window() -> Retained<NSWindow> {
    WINDOW.with(|w| w.borrow().clone().unwrap())
}

fn main() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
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
    // SAFETY: the window lives until the process exits.
    unsafe { window.setReleasedWhenClosed(false) };

    let first = Rc::new(WebKitPage::new(mtm));
    first.set_inactive_policy(InactivePolicy::Throttle);
    window.setContentView(Some(&first.ns_view()));
    WINDOW.with(|w| *w.borrow_mut() = Some(window.clone()));
    let loads = Cell::new(0);
    first.set_event_sink(Box::new(move |e| match e {
        PageEvent::FirstPaint => PAINTED.with(|p| p.set(true)),
        PageEvent::LoadFinished => {
            loads.set(loads.get() + 1);
            if loads.get() == 1 {
                first_page().load(&url("two"));
                return;
            }
            // Give the paint message a moment to arrive, then check everything.
            let _ = DispatchQueue::main().after(
                DispatchTime::try_from(Duration::from_millis(500)).unwrap(),
                second_phase,
            );
        }
        _ => {}
    }));
    first.load(&url("one"));
    PAGES.with(|v| v.borrow_mut().push(first));

    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_secs(30)).unwrap(),
        || {
            eprintln!("timeout");
            exit(4);
        },
    );
    app.run();
}

fn second_phase() {
    let page = first_page();
    check(PAINTED.with(Cell::get), "page script reported first paint");
    let pid = page.web_process_id();
    check(pid.is_some(), "web process id after load");
    check(
        pid.and_then(memory::footprint).is_some_and(|b| b > 0),
        "footprint of the web process",
    );
    let state = page.interaction_state();
    check(
        state.as_ref().is_some_and(|s| !s.is_empty()),
        "interaction state",
    );
    let state = state.unwrap();
    page.snapshot_jpeg(
        700.0,
        Box::new(move |jpeg| {
            let jpeg = jpeg.unwrap_or_default();
            check(jpeg.starts_with(&[0xFF, 0xD8]), "snapshot is a JPEG");
            let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&jpeg));
            let wide = rep.map(|r| r.pixelsWide()).unwrap_or(0);
            check(
                (650..=750).contains(&wide),
                &format!("snapshot ~700 px wide ({wide})"),
            );
            let png = onyx_engine_webkit::image::icon_png(&jpeg, 64).unwrap_or_default();
            let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png));
            check(
                png.starts_with(b"\x89PNG") && rep.is_some_and(|r| r.pixelsWide() == 64),
                "icon_png scales to 64 px PNG",
            );
            check(
                onyx_engine_webkit::image::icon_png(b"junk", 64).is_none(),
                "icon_png rejects junk",
            );
            // A small file holding a 2048 x 2048 canvas is refused before decoding.
            check(
                onyx_engine_webkit::image::icon_png(&blank_png(2048), 64).is_none(),
                "icon_png refuses huge canvases",
            );
            check(
                onyx_engine_webkit::image::icon_png(&blank_png(256), 64).is_some(),
                "icon_png takes a 256 px icon",
            );
            third_phase(&window(), &state);
        }),
    );
}

fn third_phase(window: &NSWindow, state: &[u8]) {
    let mtm = MainThreadMarker::new().unwrap();
    let fresh = Rc::new(WebKitPage::new(mtm));
    window.setContentView(Some(&fresh.ns_view()));
    let weak = Rc::downgrade(&fresh);
    fresh.set_event_sink(Box::new(move |e| {
        if e == PageEvent::LoadFinished {
            let Some(page) = weak.upgrade() else { return };
            check(
                page.current_url()
                    .is_some_and(|u| u.as_str().contains("two")),
                "restored page shows the last page",
            );
            // SAFETY: property getter on the main thread.
            check(
                unsafe { page.web_view().canGoBack() },
                "restored page can go back",
            );
            println!("all checks passed");
            exit(0);
        }
    }));
    check(fresh.restore_state(state), "restore_state accepted");
    PAGES.with(|v| v.borrow_mut().push(fresh));
}

/// A blank `edge` x `edge` PNG; it compresses to a few KB.
fn blank_png(edge: isize) -> Vec<u8> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapImageFileType, NSDeviceRGBColorSpace};
    // SAFETY: null planes let AppKit allocate an 8-bit RGBA buffer of the given size.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), edge, edge, 8, 4, true, false,
            NSDeviceRGBColorSpace, 0, 0,
        )
    }
    .unwrap();
    let props = objc2_foundation::NSDictionary::new();
    // SAFETY: an empty property dictionary is valid for PNG.
    unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }
        .unwrap()
        .to_vec()
}
