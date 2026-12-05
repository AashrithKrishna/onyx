//! Pictures of Onyx's own views, taken in-process so they work whether or not the window is on
//! the visible Space.

use std::path::Path;

use objc2_app_kit::NSImage;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSView};
use objc2_foundation::{NSDictionary, NSError};
use objc2_web_kit::{WKSnapshotConfiguration, WKWebView};

/// A PNG of `view` as AppKit draws it (web content is blank here; use [`page`]).
pub fn view(v: &NSView, path: &Path) -> bool {
    v.layoutSubtreeIfNeeded();
    let bounds = v.bounds();
    let Some(rep) = v.bitmapImageRepForCachingDisplayInRect(bounds) else {
        return false;
    };
    v.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    let Some(data) = (unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }) else {
        return false;
    };
    std::fs::write(path, data.to_vec()).is_ok()
}

/// A JPEG of the web view's page (asynchronous), next to `path` as `<name>.jpg`.
pub fn page(p: &onyx_engine_webkit::WebKitPage, path: std::path::PathBuf) {
    p.snapshot_jpeg(
        1400.0,
        Box::new(move |jpeg| {
            if let Some(j) = jpeg {
                let _ = std::fs::write(path, j);
            }
        }),
    );
}

#[allow(dead_code)]
fn _typecheck(_: &NSBitmapImageRep) {}

/// A PNG of any web view (the welcome tour's page, say), asynchronously.
pub fn webview(w: &WKWebView, path: std::path::PathBuf) {
    // SAFETY: WebKit initialiser and snapshot call on the main thread; the block is retained
    // by WebKit until it runs.
    unsafe {
        let config = WKSnapshotConfiguration::new(objc2::MainThreadMarker::new().expect("main"));
        let block = block2::RcBlock::new(move |img: *mut NSImage, _e: *mut NSError| {
            let Some(img) = img.as_ref() else { return };
            let Some(tiff) = img.TIFFRepresentation() else {
                return;
            };
            let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff) else {
                return;
            };
            if let Some(png) = rep.representationUsingType_properties(
                NSBitmapImageFileType::PNG,
                &NSDictionary::new(),
            ) {
                let _ = std::fs::write(&path, png.to_vec());
            }
        });
        w.takeSnapshotWithConfiguration_completionHandler(Some(&config), &block);
    }
}

/// A PNG of `v`'s layer tree rendered with Core Animation (for views AppKit's own caching
/// leaves blank, such as an alert sheet), falling back to [`view`].
pub fn layer(v: &NSView, path: &Path) -> bool {
    v.layoutSubtreeIfNeeded();
    let bounds = v.bounds();
    let (Some(rep), Some(layer)) = (v.bitmapImageRepForCachingDisplayInRect(bounds), v.layer()) else {
        return view(v, path);
    };
    let Some(ctx) = objc2_app_kit::NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep) else {
        return view(v, path);
    };
    // SAFETY: -[NSGraphicsContext CGContext] returns the context of `rep`, valid while `ctx`
    // lives; -[CALayer renderInContext:] only draws into it.
    unsafe {
        let cg: *mut objc2_core_graphics::CGContext = objc2::msg_send![&*ctx, CGContext];
        // Flip to AppKit's bottom-up space is already what the rep uses.
        let _: () = objc2::msg_send![&*layer, renderInContext: cg];
    }
    let Some(data) = (unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }) else {
        return false;
    };
    std::fs::write(path, data.to_vec()).is_ok()
}
