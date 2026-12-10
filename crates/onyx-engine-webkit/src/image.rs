//! Image encoding for snapshots (JPEG) and favicons (small PNG).

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSCompositingOperation,
    NSDeviceRGBColorSpace, NSGraphicsContext, NSImage, NSImageCompressionFactor,
    NSImageInterpolation,
};
use objc2_foundation::{NSData, NSDictionary, NSNumber, NSPoint, NSRect, NSSize};

/// The image as JPEG at `quality` (0–1).
pub fn jpeg(image: &NSImage, quality: f64) -> Option<Vec<u8>> {
    // SAFETY: a null proposed rect asks for the image's own size; no context or hints.
    let cg =
        unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    jpeg_of(&cg, quality)
}

/// The same from the bitmap itself: it is immutable, so a thread of its own may encode it
/// while the main thread goes on.
pub fn jpeg_of(cg: &objc2_core_graphics::CGImage, quality: f64) -> Option<Vec<u8>> {
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), cg);
    let q = NSNumber::new_f64(quality);
    // SAFETY: NSImageCompressionFactor is an immutable extern static.
    let key = unsafe { NSImageCompressionFactor };
    let props = NSDictionary::from_slices(&[key], &[&*q as &AnyObject]);
    // SAFETY: the compression factor maps to an NSNumber, as AppKit requires.
    let data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::JPEG, &props) }?;
    Some(data.to_vec())
}

/// The image as PNG.
pub fn png(image: &NSImage) -> Option<Vec<u8>> {
    // SAFETY: a null proposed rect asks for the image's own size; no context or hints.
    let cg =
        unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
    let none: &[&NSBitmapImageRepPropertyKey] = &[];
    let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::from_slices(none, &[]);
    // SAFETY: an empty property dictionary is valid for PNG.
    let data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
    Some(data.to_vec())
}

/// Largest source bitmap an icon may declare; a small file can claim a huge canvas.
const MAX_ICON_PIXELS: isize = 1024 * 1024;

/// Decodes any image AppKit reads (PNG, ICO, GIF, JPEG, …) and draws it into a `px`×`px` PNG.
/// Images whose declared size exceeds `MAX_ICON_PIXELS` (or vector images) are refused before
/// any pixels are decoded.
pub fn icon_png(bytes: &[u8], px: u32) -> Option<Vec<u8>> {
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes))?;
    let reps = image.representations();
    let fits = !reps.is_empty()
        && reps.iter().all(|r| {
            let (w, h) = (r.pixelsWide(), r.pixelsHigh());
            w > 0 && h > 0 && w.saturating_mul(h) <= MAX_ICON_PIXELS
        });
    if !fits {
        return None;
    }
    let size = image.size();
    if size.width <= 0.0 || size.height <= 0.0 {
        return None;
    }
    let px_i = px as isize;
    // SAFETY: null planes ask AppKit to allocate the buffer; the sizes describe 8-bit RGBA.
    let rep: Retained<NSBitmapImageRep> = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            px_i,
            px_i,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    ctx.setImageInterpolation(NSImageInterpolation::High);
    let edge = f64::from(px);
    image.drawInRect_fromRect_operation_fraction(
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(edge, edge)),
        NSRect::ZERO,
        NSCompositingOperation::Copy,
        1.0,
    );
    ctx.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();
    let none: &[&NSBitmapImageRepPropertyKey] = &[];
    let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::from_slices(none, &[]);
    // SAFETY: an empty property dictionary is valid for PNG.
    let data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
    Some(data.to_vec())
}
