//! Screenshots, PDF and the print operation of a `WKWebView`.

use std::cell::Cell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSColor,
    NSDeviceRGBColorSpace, NSGraphicsContext, NSImage, NSImageRep, NSPDFImageRep, NSPrintInfo,
    NSPrintOperation, NSRectFill,
};
use objc2_foundation::{NSData, NSDictionary, NSError, NSNumber, NSPoint, NSRect, NSSize};
use objc2_web_kit::{WKPDFConfiguration, WKSnapshotConfiguration};
use onyx_engine::caps::PageCapture;

use crate::{WebKitPage, image};

/// Rasterisation scale of the full-page capture (2x, like a Retina screen).
const SCALE: f64 = 2.0;

type Done = Box<dyn FnOnce(Option<Vec<u8>>)>;

impl PageCapture for WebKitPage {
    fn snapshot_visible(&self, width: Option<f64>, done: Done) {
        let view = self.web_view();
        // SAFETY: WebKit initialiser and setters on the main thread.
        let config = unsafe {
            let c = WKSnapshotConfiguration::new(MainThreadMarker::from(view));
            if let Some(w) = width {
                c.setSnapshotWidth(Some(&NSNumber::new_f64(w)));
            }
            c.setAfterScreenUpdates(false);
            c
        };
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
            // SAFETY: WebKit passes a valid NSImage or null.
            let png = unsafe { img.as_ref() }.and_then(image::png);
            if let Some(done) = done.take() {
                done(png);
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe { view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &block) };
    }

    fn pdf(&self, done: Done) {
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |data: *mut NSData, _err: *mut NSError| {
            // SAFETY: WebKit passes valid NSData or null.
            let bytes = unsafe { data.as_ref() }.map(|d| d.to_vec());
            if let Some(done) = done.take() {
                done(bytes);
            }
        });
        // SAFETY: a nil configuration captures the whole page; the block is retained by WebKit.
        unsafe {
            self.web_view()
                .createPDFWithConfiguration_completionHandler(None::<&WKPDFConfiguration>, &block)
        };
    }

    fn full_page_png(&self, max_height: u32, done: Done) {
        self.pdf(Box::new(move |pdf| {
            done(pdf.and_then(|p| rasterise(&p, max_height)))
        }));
    }
}

/// The first page of `pdf` as a PNG at 2x, cut at `max_height` pixels from the top.
fn rasterise(pdf: &[u8], max_height: u32) -> Option<Vec<u8>> {
    let rep = NSPDFImageRep::imageRepWithData(&NSData::with_bytes(pdf))?;
    let bounds = rep.bounds();
    if bounds.size.width < 1.0 || bounds.size.height < 1.0 {
        return None;
    }
    let (full_w, full_h) = (
        (bounds.size.width * SCALE).ceil(),
        (bounds.size.height * SCALE).ceil(),
    );
    let height = full_h.min(f64::from(max_height.max(1)));
    // SAFETY: null planes ask AppKit to allocate the buffer; the sizes describe 8-bit RGBA.
    let bitmap: Retained<NSBitmapImageRep> = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            full_w as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    NSColor::whiteColor().set();
    NSRectFill(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(full_w, height),
    ));
    // The bitmap's origin is bottom-left: align the page's top edge with the bitmap's top.
    let target = NSRect::new(
        NSPoint::new(0.0, height - full_h),
        NSSize::new(full_w, full_h),
    );
    let image_rep: &NSImageRep = &rep;
    image_rep.drawInRect(target);
    ctx.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();
    let none: &[&NSBitmapImageRepPropertyKey] = &[];
    let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::from_slices(none, &[]);
    // SAFETY: an empty property dictionary is valid for PNG.
    let data =
        unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
    Some(data.to_vec())
}

impl WebKitPage {
    /// The print operation for the page, for the app to run as a sheet. Nothing is printed
    /// until the app runs it.
    pub fn print_operation(&self) -> Option<Retained<NSPrintOperation>> {
        let info = NSPrintInfo::sharedPrintInfo();
        // SAFETY: WebKit creates the operation from a valid print info, on the main thread.
        Some(unsafe { self.web_view().printOperationWithPrintInfo(&info) })
    }
}
