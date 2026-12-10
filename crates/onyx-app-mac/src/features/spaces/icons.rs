//! Space and profile icons as images: a glyph (SF Symbol, emoji, picture or the dot), drawn
//! either alone (the sidebar, as in the mockup) or on a rounded tile in the icon's colour
//! (menus, the picker). Custom pictures live in `<data>/Icons/<UUID>.png`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use block2::RcBlock;
use objc2::{AnyThread, Message};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2_app_kit::{
    NSBezierPath, NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSColor,
    NSCompositingOperation, NSDeviceRGBColorSpace, NSFont, NSFontAttributeName, NSGraphicsContext,
    NSImage, NSImageInterpolation, NSImageSymbolConfiguration, NSAttributedStringNSStringDrawing,
};
use objc2_foundation::{NSArray, NSAttributedString, NSDictionary, NSPoint, NSRect, NSSize, NSString};
use onyx_core::icon::{Glyph, Icon, Rgb};
use uuid::Uuid;

/// Bigger inputs are refused before decoding.
const MAX_PICTURE_BYTES: u64 = 20 * 1024 * 1024;
/// Longest side of a stored picture, in pixels.
const PICTURE_PIXELS: f64 = 128.0;
pub const PICTURE_ERROR: &str = "Couldn't use that picture.";

/// `<data>/Icons`.
pub fn icons_dir(data: &Path) -> PathBuf {
    data.join("Icons")
}

fn picture_path(dir: &Path, id: Uuid) -> PathBuf {
    let name = id.as_hyphenated().encode_upper(&mut Uuid::encode_buffer()).to_string();
    dir.join(format!("{name}.png"))
}

/// WCAG relative luminance of an sRGB colour.
fn luminance(c: Rgb) -> f64 {
    let lin = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// The colour a bare dot is drawn in: the space's own, moved toward white or black only as far as
/// it takes to show on both a dark and a light sidebar. The default space's accent is a dark teal
/// on the default teal sidebar, where the dot was nearly invisible.
pub fn dot_colour(c: Rgb) -> Rgb {
    const DARKEST: f64 = 0.22;
    const LIGHTEST: f64 = 0.55;
    let mix = |to: u8, t: f64| {
        let m = |v: u8| (f64::from(v) + (f64::from(to) - f64::from(v)) * t).round() as u8;
        Rgb { r: m(c.r), g: m(c.g), b: m(c.b) }
    };
    for step in 0..=20 {
        let t = f64::from(step) * 0.05;
        let (lighter, darker) = (mix(255, t), mix(0, t));
        if luminance(lighter) >= DARKEST && luminance(c) < DARKEST {
            return lighter;
        }
        if luminance(darker) <= LIGHTEST && luminance(c) > LIGHTEST {
            return darker;
        }
    }
    c
}

/// True when a black glyph reads better than a white one on `c` (higher WCAG contrast).
pub fn black_on(c: Rgb) -> bool {
    let l = luminance(c);
    (l + 0.05) / 0.05 >= 1.05 / (l + 0.05)
}

fn ns(c: Rgb) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(c.r) / 255.0,
        f64::from(c.g) / 255.0,
        f64::from(c.b) / 255.0,
        1.0,
    )
}

type Key = (String, String, u32, bool);

thread_local! {
    static CACHE: RefCell<HashMap<Key, Retained<NSImage>>> = RefCell::default();
}

/// The icon at `size` points. `tile`: on a rounded square in its colour, the glyph white or
/// black by contrast. Otherwise the glyph alone: symbols are template images (the button
/// tints them), the dot is a circle in the colour. An unknown symbol or a missing picture
/// draws the dot.
pub fn image(icon: &Icon, size: f64, icons_dir: &Path, tile: bool) -> Retained<NSImage> {
    let key = (icon.glyph.to_wire(), icon.colour.to_hex(), (size * 4.0) as u32, tile);
    if let Some(i) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return i;
    }
    let made = draw(icon, size, icons_dir, tile);
    CACHE.with(|c| c.borrow_mut().insert(key, made.clone()));
    made
}

fn symbol(name: &str, points: f64, colour: Option<&NSColor>) -> Option<Retained<NSImage>> {
    let base =
        NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
    // SAFETY: NSFontWeightMedium is an immutable extern static.
    let weight = unsafe { objc2_app_kit::NSFontWeightMedium };
    let mut config = NSImageSymbolConfiguration::configurationWithPointSize_weight(points, weight);
    if let Some(c) = colour {
        let palette = NSImageSymbolConfiguration::configurationWithPaletteColors(
            &NSArray::from_retained_slice(&[c.retain()]),
        );
        config = config.configurationByApplyingConfiguration(&palette);
    }
    base.imageWithSymbolConfiguration(&config)
}

fn picture(icons_dir: &Path, id: Uuid) -> Option<Retained<NSImage>> {
    let path = picture_path(icons_dir, id);
    NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path.to_str()?))
}

/// Draws `img` centred in `rect`, scaled to fit `edge`.
fn draw_centered(img: &NSImage, bounds: NSRect, edge: f64) {
    let s = img.size();
    let k = edge / s.width.max(s.height).max(1.0);
    let (w, h) = (s.width * k, s.height * k);
    let r = NSRect::new(
        NSPoint::new(
            bounds.origin.x + (bounds.size.width - w) / 2.0,
            bounds.origin.y + (bounds.size.height - h) / 2.0,
        ),
        NSSize::new(w, h),
    );
    img.drawInRect_fromRect_operation_fraction(r, NSRect::ZERO, NSCompositingOperation::SourceOver, 1.0);
}

fn draw_emoji(e: &str, bounds: NSRect, points: f64) {
    let font = NSFont::systemFontOfSize(points);
    // SAFETY: NSFontAttributeName is an immutable extern static; its value is an NSFont.
    let attrs = unsafe {
        NSDictionary::<NSString, AnyObject>::from_slices(&[NSFontAttributeName], &[&*font as &AnyObject])
    };
    // SAFETY: the dictionary maps attribute names to valid values.
    let text = unsafe {
        NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(e), Some(&attrs))
    };
    let s = text.size();
    text.drawAtPoint(NSPoint::new(
        bounds.origin.x + (bounds.size.width - s.width) / 2.0,
        bounds.origin.y + (bounds.size.height - s.height) / 2.0,
    ));
}

fn draw(icon: &Icon, size: f64, icons_dir: &Path, tile: bool) -> Retained<NSImage> {
    let colour = icon.colour;
    let mut glyph = icon.glyph.clone();
    let known = match &glyph {
        Glyph::Symbol(name) => symbol(name, 10.0, None).is_some(),
        Glyph::Image(id) => picture(icons_dir, *id).is_some(),
        _ => true,
    };
    if !known {
        glyph = Glyph::Dot;
    }
    // A bare symbol is a template the button tints; everything else is drawn by hand.
    if let (Glyph::Symbol(name), false) = (&glyph, tile)
        && let Some(i) = symbol(name, size * 0.8, None)
    {
        i.setTemplate(true);
        return i;
    }
    let dir = icons_dir.to_path_buf();
    let handler = RcBlock::new(move |bounds: NSRect| -> Bool {
        let fill = ns(colour);
        let dot_fill = ns(dot_colour(colour));
        let ink = if black_on(colour) {
            NSColor::blackColor()
        } else {
            NSColor::whiteColor()
        };
        if let Glyph::Image(id) = &glyph {
            // A picture fills the whole tile, clipped to its corners.
            if let Some(img) = picture(&dir, *id) {
                let r = size * 0.28;
                NSGraphicsContext::saveGraphicsState_class();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, r, r).addClip();
                draw_centered(&img, bounds, size);
                NSGraphicsContext::restoreGraphicsState_class();
            }
            return Bool::YES;
        }
        if tile {
            fill.setFill();
            let r = size * 0.28;
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, r, r).fill();
        }
        match &glyph {
            Glyph::Dot => {
                let d = size * if tile { 0.36 } else { 0.5 };
                let dot = NSRect::new(
                    NSPoint::new((size - d) / 2.0, (size - d) / 2.0),
                    NSSize::new(d, d),
                );
                if tile { &ink } else { &dot_fill }.setFill();
                NSBezierPath::bezierPathWithOvalInRect(dot).fill();
            }
            Glyph::Symbol(name) => {
                if let Some(i) = symbol(name, size * 0.5, Some(&ink)) {
                    draw_centered(&i, bounds, size * 0.58);
                }
            }
            Glyph::Emoji(e) => draw_emoji(e, bounds, size * if tile { 0.6 } else { 0.8 }),
            Glyph::Image(_) => {}
        }
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(size, size), false, &handler)
}

/// Reads a picture, downscales it to 128 px on its longest side and stores it as PNG.
pub fn import_picture(path: &Path, icons_dir: &Path) -> Result<Uuid, String> {
    let err = || PICTURE_ERROR.to_string();
    let len = std::fs::metadata(path).map_err(|_| err())?.len();
    if len > MAX_PICTURE_BYTES {
        return Err(err());
    }
    let bytes = std::fs::read(path).map_err(|_| err())?;
    let png = downscaled_png(&bytes).ok_or_else(err)?;
    let id = Uuid::new_v4();
    std::fs::create_dir_all(icons_dir).map_err(|_| err())?;
    onyx_store::atomic::write(&picture_path(icons_dir, id), &png).map_err(|_| err())?;
    Ok(id)
}

fn downscaled_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let out = downscaled_rep(bytes, PICTURE_PIXELS)?;
    let none: &[&NSBitmapImageRepPropertyKey] = &[];
    let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::from_slices(none, &[]);
    // SAFETY: an empty property dictionary is valid for PNG.
    let data =
        unsafe { out.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
    Some(data.to_vec())
}

/// `bytes` (any image) as an image at most `max_px` on its longer side, with the full-size decode
/// dropped: for small displays of big pictures (tab previews), so memory holds only the small one.
/// `scale` is the backing scale of the screen it will show on (1 or 2), so its point size is its
/// real size there and the picture stays sharp.
pub(crate) fn thumbnail(bytes: &[u8], max_px: f64, scale: f64) -> Option<Retained<NSImage>> {
    let data = objc2_core_foundation::CFData::from_bytes(bytes);
    // SAFETY: no options: the data is any image format ImageIO reads.
    let source = unsafe { objc2_image_io::CGImageSource::with_data(&data, None) }?;
    thumbnail_of(&source, max_px, scale)
}

/// [`thumbnail`] of the image file at `path`, read by ImageIO straight from the file: the
/// compressed bytes never become a `Vec` in the heap.
pub(crate) fn thumbnail_path(path: &std::path::Path, max_px: f64, scale: f64) -> Option<Retained<NSImage>> {
    let url = objc2_core_foundation::CFURL::from_file_path(path)?;
    // SAFETY: no options: the file is any image format ImageIO reads.
    let source = unsafe { objc2_image_io::CGImageSource::with_url(&url, None) }?;
    thumbnail_of(&source, max_px, scale)
}

fn thumbnail_of(source: &objc2_image_io::CGImageSource, max_px: f64, scale: f64) -> Option<Retained<NSImage>> {
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFString, CFType};
    use objc2_image_io::{
        kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
        kCGImageSourceShouldCache, kCGImageSourceThumbnailMaxPixelSize,
    };
    // ImageIO scales while it decodes (a JPEG at 1/2, 1/4 or 1/8 straight from the file), so the
    // full-size bitmap (20 MB for a Retina page) is never built, then freed to fragment the heap.
    let max = CFNumber::new_i64(max_px.max(1.0) as i64);
    let (yes, no) = (CFBoolean::new(true), CFBoolean::new(false));
    // SAFETY: the keys are the CFString constants ImageIO documents; the values are the
    // CFNumber and CFBoolean types it expects for them.
    let options: objc2_core_foundation::CFRetained<CFDictionary<CFString, CFType>> = unsafe {
        CFDictionary::from_slices(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
                kCGImageSourceShouldCache,
            ],
            &[yes.as_ref(), yes.as_ref(), max.as_ref(), no.as_ref()],
        )
    };
    // SAFETY: index 0 of a one-image source; the options dictionary is of the documented shape.
    let cg = unsafe { source.thumbnail_at_index(0, Some(options.as_opaque())) }?;
    let scale = if scale >= 1.0 { scale } else { 2.0 };
    let size = NSSize::new(
        objc2_core_graphics::CGImage::width(Some(&cg)) as f64 / scale,
        objc2_core_graphics::CGImage::height(Some(&cg)) as f64 / scale,
    );
    Some(NSImage::initWithCGImage_size(NSImage::alloc(), &cg, size))
}

fn downscaled_rep(bytes: &[u8], max_px: f64) -> Option<Retained<NSBitmapImageRep>> {
    let image =
        NSImage::initWithData(NSImage::alloc(), &objc2_foundation::NSData::with_bytes(bytes))?;
    // Pixel size from the bitmap, not the point size (a 144 dpi file reports half).
    let rep = image.representations().firstObject()?;
    let (w, h) = (rep.pixelsWide() as f64, rep.pixelsHigh() as f64);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let k = (max_px / w.max(h)).min(1.0);
    let (pw, ph) = ((w * k).round().max(1.0), (h * k).round().max(1.0));
    // SAFETY: null planes ask AppKit to allocate the buffer; the sizes describe 8-bit RGBA.
    let out: Retained<NSBitmapImageRep> = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            pw as isize,
            ph as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&out)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    ctx.setImageInterpolation(NSImageInterpolation::High);
    image.drawInRect_fromRect_operation_fraction(
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(pw, ph)),
        NSRect::ZERO,
        NSCompositingOperation::Copy,
        1.0,
    );
    ctx.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();
    Some(out)
}

/// Pictures in `icons_dir` that no space or profile uses.
pub fn unused_pictures(icons_dir: &Path, in_use: &HashSet<Uuid>) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(icons_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().is_some_and(|x| x == "png")
                && p.file_stem()
                    .and_then(|s| Uuid::parse_str(&s.to_string_lossy()).ok())
                    .is_some_and(|id| !in_use.contains(&id))
        })
        .collect()
}

/// Every picture a space or profile names, tombstoned spaces included (undo may need them).
pub fn pictures_in_use(tree: &onyx_core::tree::TabTree) -> HashSet<Uuid> {
    let spaces = tree.spaces.iter().flat_map(|s| [Some(s.icon.as_str()), s.profile_icon.as_deref()]).flatten();
    // Tabs and folders with their own icon too.
    let items = tree.items.iter().filter_map(|i| i.custom_icon.as_deref());
    spaces
        .chain(items)
        .filter_map(|w| match Glyph::parse(w) {
            Glyph::Image(id) => Some(id),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unused_pictures_finds_only_unreferenced() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        for id in [a, b] {
            std::fs::write(picture_path(dir.path(), id), b"x").unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        let unused = unused_pictures(dir.path(), &HashSet::from([a]));
        assert_eq!(unused, vec![picture_path(dir.path(), b)]);
    }

    #[test]
    fn a_dark_dot_is_lightened_to_show_and_keeps_its_hue() {
        let accent = Rgb::from_hex(onyx_core::changes::ONYX_ACCENT).unwrap();
        let dot = dot_colour(accent);
        assert!(luminance(dot) >= 0.22, "{dot:?}");
        assert!(dot.g > dot.r && dot.g >= dot.b, "still teal: {dot:?}");
        // A colour that already shows is left alone; a near-white one is darkened.
        let mid = Rgb::from_hex("#3B82F6").unwrap();
        assert_eq!(dot_colour(mid), mid);
        assert!(luminance(dot_colour(Rgb::from_hex("#FFFFFF").unwrap())) <= 0.55);
        assert!(luminance(dot_colour(Rgb::from_hex("#000000").unwrap())) >= 0.22);
    }

    #[test]
    fn contrast_picks_black_on_light_and_white_on_dark() {
        assert!(black_on(Rgb::from_hex("#FFFFFF").unwrap()));
        assert!(!black_on(Rgb::from_hex("#1E1E1E").unwrap()));
    }

    #[test]
    fn import_rejects_non_image() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.png");
        std::fs::write(&f, b"not a picture").unwrap();
        assert_eq!(
            import_picture(&f, &dir.path().join("Icons")),
            Err(PICTURE_ERROR.to_string())
        );
    }

    /// The pixel size of the bitmap behind `image`.
    fn pixels(image: &NSImage) -> (usize, usize) {
        // SAFETY: a null rect, context and hints are all valid for this call.
        let cg = unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }.unwrap();
        (objc2_core_graphics::CGImage::width(Some(&cg)), objc2_core_graphics::CGImage::height(Some(&cg)))
    }

    #[test]
    fn thumbnail_keeps_only_the_small_size() {
        // SAFETY: as in `downscaled_png`.
        let rep: Retained<NSBitmapImageRep> = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), std::ptr::null_mut(), 3000, 2000, 8, 4, true, false,
                NSDeviceRGBColorSpace, 0, 0,
            )
        }
        .unwrap();
        let none: &[&NSBitmapImageRepPropertyKey] = &[];
        let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::from_slices(none, &[]);
        // SAFETY: as above.
        let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }
            .unwrap();
        let small = thumbnail(&png.to_vec(), 480.0, 1.0).unwrap();
        assert_eq!(small.size().width, 480.0, "1x: one point per pixel");
        assert_eq!(pixels(&small), (480, 320));
        assert_eq!(small.representations().count(), 1, "only the small bitmap is held");
    }

    #[test]
    fn thumbnail_never_enlarges() {
        // SAFETY: as in `downscaled_png`.
        let rep: Retained<NSBitmapImageRep> = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), std::ptr::null_mut(), 100, 50, 8, 4, true, false,
                NSDeviceRGBColorSpace, 0, 0,
            )
        }
        .unwrap();
        let none: &[&NSBitmapImageRepPropertyKey] = &[];
        let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::from_slices(none, &[]);
        // SAFETY: as above.
        let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }
            .unwrap();
        let small = thumbnail(&png.to_vec(), 480.0, 2.0).unwrap();
        assert_eq!(pixels(&small), (100, 50), "a small picture stays its size");
    }

    #[test]
    fn import_downscales_to_128() {
        let dir = tempfile::tempdir().unwrap();
        // A 512x256 PNG, made with the same bitmap path.
        // SAFETY: as in `downscaled_png`.
        let rep: Retained<NSBitmapImageRep> = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), std::ptr::null_mut(), 512, 256, 8, 4, true, false,
                NSDeviceRGBColorSpace, 0, 0,
            )
        }
        .unwrap();
        let none: &[&NSBitmapImageRepPropertyKey] = &[];
        let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::from_slices(none, &[]);
        // SAFETY: as above.
        let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }
            .unwrap();
        let src = dir.path().join("big.png");
        std::fs::write(&src, png.to_vec()).unwrap();
        let icons = dir.path().join("Icons");
        let id = import_picture(&src, &icons).unwrap();
        let stored = std::fs::read(picture_path(&icons, id)).unwrap();
        let img = NSImage::initWithData(NSImage::alloc(), &objc2_foundation::NSData::with_bytes(&stored)).unwrap();
        let r = img.representations().firstObject().unwrap();
        assert_eq!((r.pixelsWide(), r.pixelsHigh()), (128, 64));
    }

    /// `phys_footprint` of this process in MB.
    fn footprint_mb() -> f64 {
        let mut buffer = [0u64; 64];
        // SAFETY: the buffer is larger than a `rusage_info_v2`; the call fills it or fails.
        let status = unsafe { libc::proc_pid_rusage(std::process::id() as i32, 2, buffer.as_mut_ptr().cast()) };
        assert_eq!(status, 0);
        buffer[2 + 7] as f64 / 1_048_576.0
    }

    /// Cover decode: the old way (whole JPEG read into a Vec, `NSImage` from the data, full
    /// bitmap) against ImageIO from the path at the page area's size. Run by hand:
    /// `cargo test -p onyx-app-mac decode_from_path -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, run by hand"]
    fn decode_from_path_holds_less_than_decoding_from_a_vec() {
        // A noisy 2880x1800 JPEG (a Retina page area's worth of 2x snapshot, the old size).
        let (w, h) = (2880isize, 1800isize);
        // SAFETY: as in `downscaled_png`.
        let rep: Retained<NSBitmapImageRep> = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), std::ptr::null_mut(), w, h, 8, 4, true, false,
                NSDeviceRGBColorSpace, 0, 0,
            )
        }
        .unwrap();
        // SAFETY: the rep owns w*h*4 bytes of pixel data.
        let px = unsafe { std::slice::from_raw_parts_mut(rep.bitmapData(), (w * h * 4) as usize) };
        let mut x = 12345u32;
        for b in px.iter_mut() {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            *b = (x >> 24) as u8 & 0xE0;
        }
        let none: &[&NSBitmapImageRepPropertyKey] = &[];
        let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::from_slices(none, &[]);
        // SAFETY: as above.
        let jpeg = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::JPEG, &props) }.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        std::fs::write(&path, jpeg.to_vec()).unwrap();
        drop(rep);
        let max_px = 2880.0;
        let measure = |f: &dyn Fn() -> Retained<NSImage>| {
            let before = footprint_mb();
            let mut peak = before;
            let held: Vec<_> = (0..4)
                .map(|_| {
                    let i = f();
                    peak = peak.max(footprint_mb());
                    i
                })
                .collect();
            let held_mb = footprint_mb() - before;
            drop(held);
            (peak - before, held_mb)
        };
        let old = measure(&|| {
            let bytes = std::fs::read(&path).unwrap();
            let image = NSImage::initWithData(NSImage::alloc(), &objc2_foundation::NSData::with_bytes(&bytes)).unwrap();
            // The cover took its CGImage (the full decode) from it.
            // SAFETY: as in `pixels`.
            let _ = unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) };
            image
        });
        let new = measure(&|| thumbnail_path(&path, max_px, 1.0).unwrap());
        eprintln!("old: peak +{:.1} MB, held +{:.1} MB for 4 images; ImageIO from path: peak +{:.1} MB, held +{:.1} MB", old.0, old.1, new.0, new.1);
        // Neither path holds the compressed bytes; the new one must not hold more.
        assert!(new.1 <= old.1 + 1.0);
    }
}
