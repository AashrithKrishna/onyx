//! A theme's background image: kept in `theme-images/` in the data folder under a name made
//! from its content, drawn behind the gradient with a fit, a blur and a dim.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use dispatch2::DispatchQueue;
use onyx_browser::favicons::Lru;

use objc2::rc::Retained;
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSBitmapImageRep, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage,
};
use objc2_foundation::{NSRect, NSSize, NSString};
use onyx_core::theme::overrides::{BLUR_MAX, Background, Fit};
use onyx_core::theme::package::{ImageKind, MAX_IMAGE_SIDE, sniff_image};

use crate::features::window::look::rgba_image;

const DIR: &str = "theme-images";
/// A blurred image is made at most this wide: a blur hides the detail anyway.
const WORK_WIDTH: u32 = 640;

fn extension(kind: ImageKind) -> &'static str {
    match kind {
        ImageKind::Png => "png",
        ImageKind::Jpeg => "jpg",
        ImageKind::Heic => "heic",
    }
}

/// FNV-1a, 64 bit: a stable name for the same bytes.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Checks `bytes` (PNG, JPEG or HEIC, at most 4096 px a side) and keeps them in the store.
/// Returns the stored file's name.
pub fn store(data_dir: &Path, bytes: &[u8]) -> Result<String, String> {
    let (kind, w, h) = sniff_image(bytes)?;
    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
        return Err(format!("The image is {w} by {h} pixels; the most is {MAX_IMAGE_SIDE}."));
    }
    let name = format!("{:016x}.{}", fnv(bytes), extension(kind));
    let dir = data_dir.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(&name);
    if path.exists() {
        // A re-picked image is new again for `prune`'s grace.
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(std::time::SystemTime::now()))
            .map_err(|e| e.to_string())?;
    } else {
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    }
    Ok(name)
}

pub fn path(data_dir: &Path, name: &str) -> Option<PathBuf> {
    onyx_core::theme::overrides::safe_file_name(name).then(|| data_dir.join(DIR).join(name))
}

pub fn read(data_dir: &Path, name: &str) -> Option<Vec<u8>> {
    std::fs::read(path(data_dir, name)?).ok()
}

/// Where `image` (w, h) is drawn inside `bounds` (w, h), as (x, y, w, h) with y up.
pub fn fit_rect(fit: Fit, image: (f64, f64), bounds: (f64, f64)) -> (f64, f64, f64, f64) {
    let (iw, ih) = (image.0.max(1.0), image.1.max(1.0));
    let (bw, bh) = bounds;
    let scale = match fit {
        Fit::Stretch => return (0.0, 0.0, bw, bh),
        Fit::Cover => (bw / iw).max(bh / ih),
        Fit::Contain => (bw / iw).min(bh / ih),
        Fit::Center => 1.0,
    };
    let (w, h) = (iw * scale, ih * scale);
    ((bw - w) / 2.0, (bh - h) / 2.0, w, h)
}

/// A separable box blur of premultiplied RGBA8, three passes (close to a gaussian).
pub fn box_blur(px: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 || px.len() != w * h * 4 {
        return;
    }
    let mut tmp = vec![0u8; px.len()];
    for _ in 0..3 {
        pass(px, &mut tmp, w, h, radius, true);
        pass(&tmp, px, w, h, radius, false);
    }
}

fn pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (len, lines) = if horizontal { (w, h) } else { (h, w) };
    let idx = |line: usize, i: usize| {
        if horizontal { (line * w + i) * 4 } else { (i * w + line) * 4 }
    };
    for line in 0..lines {
        for c in 0..4 {
            for i in 0..len {
                let lo = i.saturating_sub(r);
                let hi = (i + r).min(len - 1);
                let sum: u32 = (lo..=hi).map(|j| u32::from(src[idx(line, j) + c])).sum();
                dst[idx(line, i) + c] = (sum / (hi - lo + 1) as u32) as u8;
            }
        }
    }
}

/// The blur radius in pixels of a `blur` (0–40) on an image `width` px wide.
pub fn blur_radius(blur: f64, width: u32) -> usize {
    (blur.clamp(0.0, BLUR_MAX) / BLUR_MAX * 0.06 * f64::from(width)).round() as usize
}

/// Deletes the stored images no theme names (`referenced`) that were last written more than
/// `min_age` ago (a just-chosen image is not yet in any theme). Returns how many went.
pub fn prune(
    data_dir: &Path,
    referenced: &std::collections::HashSet<String>,
    min_age: std::time::Duration,
) -> usize {
    let Ok(entries) = std::fs::read_dir(data_dir.join(DIR)) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut removed = 0;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if referenced.contains(&name) || !onyx_core::theme::overrides::safe_file_name(&name) {
            continue;
        }
        let old_enough = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age >= min_age);
        if old_enough && std::fs::remove_file(e.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// What the backdrop draws.
#[derive(Clone)]
pub struct Paint {
    pub image: Retained<NSImage>,
    pub fit: Fit,
    pub dim: f64,
}

/// Decoded (and blurred) images kept for the spaces around the current one.
const CACHE_CAP: usize = 8;

thread_local! {
    static CACHE: RefCell<Lru<Retained<NSImage>>> = RefCell::new(Lru::new(CACHE_CAP));
    /// Keys being decoded on a worker thread.
    static PENDING: RefCell<HashSet<String>> = RefCell::default();
}

/// How many images have been decoded, for the self-test.
pub static DECODES: AtomicUsize = AtomicUsize::new(0);

/// How many of those were made on the main thread (by [`load`], for an image the user just chose);
/// the swipe's frame test asserts it stays 0 across a cache miss.
pub static MAIN_DECODES: AtomicUsize = AtomicUsize::new(0);

/// Forgets every decoded image (for the frame test's cache-miss check).
pub fn clear_cache() {
    CACHE.with(|c| *c.borrow_mut() = Lru::new(CACHE_CAP));
}

fn key(bg: &Background) -> String {
    format!("{}|{}", bg.image, bg.blur.to_bits())
}

/// An image built on a worker thread and handed to the main thread whole.
struct Ready(Retained<NSImage>);
// SAFETY: the image is fully decoded (or backed by a finished bitmap) before it is sent, and
// the worker keeps no reference to it, so only one thread ever touches it.
unsafe impl Send for Ready {}

/// Draws `image` into a premultiplied RGBA8 bitmap `w` by `h`.
fn rasterize(image: &NSImage, w: usize, h: usize) -> Option<Vec<u8>> {
    // SAFETY: null planes ask AppKit to allocate the buffer; 8-bit RGBA, premultiplied.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w as isize,
            h as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            (w * 4) as isize,
            32,
        )
    }?;
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    image.drawInRect(NSRect::new(
        objc2_foundation::NSPoint::ZERO,
        NSSize::new(w as f64, h as f64),
    ));
    NSGraphicsContext::restoreGraphicsState_class();
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    // SAFETY: AppKit allocated w * h pixels of 4 bytes each for this rep.
    Some(unsafe { std::slice::from_raw_parts(data, w * h * 4) }.to_vec())
}

/// Reads and (for a blur) blurs the image; safe on any thread.
fn make(data_dir: &Path, bg: &Background) -> Option<Retained<NSImage>> {
    let file = path(data_dir, &bg.image)?;
    let original =
        NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(&file.to_string_lossy()))?;
    DECODES.fetch_add(1, Ordering::Relaxed);
    let size = original.size();
    if bg.blur > 0.0 && size.width >= 1.0 && size.height >= 1.0 {
        let w = (size.width as u32).clamp(1, WORK_WIDTH);
        let h = ((size.height * f64::from(w) / size.width).round() as u32).max(1);
        let mut px = rasterize(&original, w as usize, h as usize)?;
        box_blur(&mut px, w as usize, h as usize, blur_radius(bg.blur, w));
        let blurred = rgba_image(w, h, &px)?;
        // Keep the original's aspect, so the fit maths sees the same shape.
        blurred.setSize(NSSize::new(f64::from(w), f64::from(h)));
        Some(blurred)
    } else {
        // SAFETY: a null proposed rect asks for the image's own size; no context or hints.
        // Asking for the bitmap decodes it now, not on the first draw.
        let _ = unsafe { original.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) };
        Some(original)
    }
}

fn paint_of(image: Retained<NSImage>, bg: &Background) -> Paint {
    Paint {
        image,
        fit: bg.fit,
        dim: bg.dim.clamp(0.0, onyx_core::theme::overrides::DIM_MAX),
    }
}

/// The paint for `bg`, or `None` when its file is missing or unreadable. Decodes here on a
/// cache miss: for an image the user just chose or is editing.
pub fn load(_mtm: MainThreadMarker, data_dir: &Path, bg: &Background) -> Option<Paint> {
    let k = key(bg);
    let cached = CACHE.with(|c| c.borrow_mut().get(&k));
    let image = match cached {
        Some(i) => i,
        None => {
            MAIN_DECODES.fetch_add(1, Ordering::Relaxed);
            let image = make(data_dir, bg)?;
            CACHE.with(|c| c.borrow_mut().put(k, image.clone()));
            image
        }
    };
    Some(paint_of(image, bg))
}

/// The paint for `bg` only if it is already decoded; otherwise starts decoding it on a worker
/// (`done` runs on the main thread when it lands) and answers `None`. A space switch uses
/// this, so it never waits for a decode.
pub fn cached_or_warm(data_dir: &Path, bg: &Background, done: fn()) -> Option<Paint> {
    let hit = CACHE.with(|c| c.borrow_mut().get(&key(bg)));
    match hit {
        Some(image) => Some(paint_of(image, bg)),
        None => {
            warm(data_dir, bg, done);
            None
        }
    }
}

/// Whether `bg` is decoded and ready.
pub fn is_cached(bg: &Background) -> bool {
    CACHE.with(|c| c.borrow_mut().get(&key(bg)).is_some())
}

/// Whether `bg` is being decoded on a worker.
pub fn is_pending(bg: &Background) -> bool {
    PENDING.with(|p| p.borrow().contains(&key(bg)))
}

/// Decodes `bg` on a worker thread unless it is cached or already being decoded; `done` runs
/// on the main thread once it is in the cache.
pub fn warm(data_dir: &Path, bg: &Background, done: fn()) {
    let k = key(bg);
    if is_cached(bg) || !PENDING.with(|p| p.borrow_mut().insert(k.clone())) {
        return;
    }
    let (data_dir, bg) = (data_dir.to_path_buf(), bg.clone());
    std::thread::spawn(move || {
        let made = make(&data_dir, &bg).map(Ready);
        DispatchQueue::main().exec_async(move || {
            PENDING.with(|p| p.borrow_mut().remove(&k));
            match made {
                Some(Ready(image)) => {
                    CACHE.with(|c| c.borrow_mut().put(k, image));
                    done();
                }
                None => eprintln!("onyx: couldn't decode background image {k}"),
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    #[test]
    fn a_worker_thread_can_decode_and_blur() {
        // A real 1x1 PNG.
        let bytes = [
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1,
            0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x64, 0x60, 0xf8, 0x5f, 0x0f, 0, 2, 0x87, 1, 0x80, 0xeb, 0x47, 0xba, 0x92, 0, 0, 0, 0,
            0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let dir = tempfile::tempdir().unwrap();
        let name = store(dir.path(), &bytes).unwrap();
        for blur in [0.0, 9.0] {
            let bg = Background { image: name.clone(), fit: Fit::Cover, blur, dim: 0.0 };
            let path = dir.path().to_path_buf();
            let made = std::thread::spawn(move || make(&path, &bg).is_some()).join().unwrap();
            assert!(made, "blur {blur}");
        }
    }

    #[test]
    fn store_names_by_content_and_refuses_bad_images() {
        let dir = tempfile::tempdir().unwrap();
        let a = store(dir.path(), &png(10, 10)).unwrap();
        assert_eq!(a, store(dir.path(), &png(10, 10)).unwrap());
        assert_ne!(a, store(dir.path(), &png(11, 10)).unwrap());
        assert!(a.ends_with(".png"));
        assert_eq!(read(dir.path(), &a).unwrap(), png(10, 10));
        assert!(store(dir.path(), &png(5000, 10)).is_err());
        assert!(store(dir.path(), b"hello").is_err());
        assert!(path(dir.path(), "../x.png").is_none());
    }

    #[test]
    fn store_refreshes_the_age_of_an_existing_image() {
        use std::time::{Duration, SystemTime};
        let dir = tempfile::tempdir().unwrap();
        let name = store(dir.path(), &png(10, 10)).unwrap();
        let file = dir.path().join(DIR).join(&name);
        let old = SystemTime::now() - Duration::from_secs(86_400 * 30);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
        assert_eq!(prune(dir.path(), &Default::default(), Duration::from_secs(60)), 1);
        // Same again, but re-picked before the prune: the grace holds.
        store(dir.path(), &png(10, 10)).unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
        store(dir.path(), &png(10, 10)).unwrap();
        assert_eq!(prune(dir.path(), &Default::default(), Duration::from_secs(60)), 0);
        assert!(read(dir.path(), &name).is_some());
    }

    #[test]
    fn prune_keeps_what_is_named_and_what_is_new() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let keep = store(dir.path(), &png(10, 10)).unwrap();
        let drop = store(dir.path(), &png(11, 10)).unwrap();
        std::fs::write(dir.path().join(DIR).join("notes.txt"), "x").unwrap();
        let named: std::collections::HashSet<String> = [keep.clone()].into();
        // Both are fresh: a long grace keeps them.
        assert_eq!(prune(dir.path(), &named, Duration::from_secs(60)), 0);
        assert_eq!(prune(dir.path(), &named, Duration::ZERO), 1);
        assert!(read(dir.path(), &keep).is_some());
        assert!(read(dir.path(), &drop).is_none());
        // A file that is not a stored image is left alone.
        assert!(dir.path().join(DIR).join("notes.txt").exists());
    }

    #[test]
    fn fit_rects() {
        let img = (200.0, 100.0);
        let b = (100.0, 100.0);
        assert_eq!(fit_rect(Fit::Stretch, img, b), (0.0, 0.0, 100.0, 100.0));
        assert_eq!(fit_rect(Fit::Cover, img, b), (-50.0, 0.0, 200.0, 100.0));
        assert_eq!(fit_rect(Fit::Contain, img, b), (0.0, 25.0, 100.0, 50.0));
        assert_eq!(fit_rect(Fit::Center, img, b), (-50.0, 0.0, 200.0, 100.0));
    }

    #[test]
    fn blur_spreads_a_point_and_keeps_a_flat_image_flat() {
        let (w, h) = (9, 9);
        let mut px = vec![0u8; w * h * 4];
        let mid = (4 * w + 4) * 4;
        px[mid..mid + 4].copy_from_slice(&[255; 4]);
        box_blur(&mut px, w, h, 2);
        assert!(px[mid] < 255 && px[mid] > 0);
        assert!(px[(4 * w + 2) * 4] > 0);
        let mut flat = vec![100u8; w * h * 4];
        box_blur(&mut flat, w, h, 3);
        assert!(flat.iter().all(|&v| v == 100));
        assert_eq!(blur_radius(0.0, 640), 0);
        assert!(blur_radius(40.0, 640) > blur_radius(10.0, 640));
    }
}
