//! Favicons for sidebar rows: a decoded LRU over PNGs on disk, filled by fetching the icon a
//! page links to after it loads.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSFont, NSFontAttributeName, NSFontWeightSemibold,
    NSForegroundColorAttributeName, NSImage, NSStringDrawing,
};
use objc2_foundation::{NSData, NSDictionary, NSPoint, NSRect, NSSize, NSString};
use onyx_browser::favicons::{self, IconLink, Lru};
use onyx_store::favicons::FaviconDisk;
use url::Url;

/// What a fetch thread hands back. Posted from `drop`, so the key leaves `pending` even when the
/// fetch panics.
struct Delivery {
    owner: u64,
    key: String,
    png: Option<Vec<u8>>,
    done: fn(),
}

impl Drop for Delivery {
    fn drop(&mut self) {
        let (owner, key, png, done) = (
            self.owner,
            std::mem::take(&mut self.key),
            self.png.take(),
            self.done,
        );
        DispatchQueue::main().exec_async(move || {
            if let Some(b) = crate::features::window::find(owner) {
                b.favicons().store(key, png, done);
            }
        });
    }
}

/// How many row icons `warm` fetches at once.
const MAX_WARM_FETCHES: usize = 4;

pub struct Favicons {
    disk: Arc<FaviconDisk>,
    lru: RefCell<Lru<Retained<NSImage>>>,
    /// Keys with a fetch in flight.
    pending: RefCell<HashSet<String>>,
    /// Keys with nothing on disk, so redraws don't re-read the disk for them.
    missing: RefCell<HashSet<String>>,
    /// A private window's: reads stored icons but never fetches or writes one.
    private: bool,
    /// Sites `warm` already tried this session, so a site with no icon isn't asked again.
    tried: RefCell<HashSet<String>>,
    /// The window these icons belong to; fetched icons are stored back here.
    owner: Cell<u64>,
}

impl Favicons {
    pub fn new(dir: PathBuf) -> Favicons {
        Favicons {
            disk: Arc::new(FaviconDisk::open(dir)),
            lru: RefCell::new(Lru::new(favicons::LRU_CAP)),
            pending: RefCell::default(),
            missing: RefCell::default(),
            private: false,
            tried: RefCell::default(),
            owner: Cell::new(0),
        }
    }

    /// Names the window that owns this cache (set once, when the window opens).
    pub fn set_owner(&self, window: u64) {
        self.owner.set(window);
    }

    /// For a private window: nothing it visits is fetched or stored.
    pub fn private(dir: PathBuf) -> Favicons {
        Favicons {
            private: true,
            ..Favicons::new(dir)
        }
    }

    /// The icon for a page's site, from memory or disk.
    pub fn image(&self, url: &Url) -> Option<Retained<NSImage>> {
        let key = favicons::key(url)?;
        if let Some(image) = self.lru.borrow_mut().get(&key) {
            return Some(image);
        }
        if self.missing.borrow().contains(&key) {
            return None;
        }
        let Some(png) = self.disk.get(&key) else {
            self.missing.borrow_mut().insert(key);
            return None;
        };
        let image = decode(&png)?;
        self.lru.borrow_mut().put(key, image.clone());
        Some(image)
    }

    /// The site's icon, or a monogram tile in the site's colour when it has none (never a bare
    /// globe). `side` is the edge in points.
    pub fn image_or_monogram(&self, url: &Url, side: f64) -> Retained<NSImage> {
        self.image(url).map_or_else(
            || monogram(url, side),
            |i| {
                // A copy: the cached image stays 16 pt for the rows.
                // SAFETY: -[NSImage copy] returns a new NSImage.
                let copy: Retained<NSImage> = unsafe { objc2::msg_send![&*i, copy] };
                copy.setSize(NSSize::new(side, side));
                copy
            },
        )
    }

    /// The icon for a visible row (sidebar, favourite, Library, History): the site's, else a
    /// monogram while `warm` looks for it. The redraw when it arrives covers the sidebars and
    /// the open Library.
    pub fn row_icon(&self, url: &Url, side: f64) -> Retained<NSImage> {
        if self.image(url).is_none() {
            self.warm(url, icon_arrived);
        }
        self.image_or_monogram(url, side)
    }

    /// Whether `warm` has already gone looking for this site's icon this session (the
    /// self-test's proof that a History list contacts no site).
    pub fn was_looked_up(&self, page: &Url) -> bool {
        favicons::key(page).is_some_and(|k| self.tried.borrow().contains(&k))
    }

    /// For a row whose page hasn't loaded since its icon went missing (imported or sleeping
    /// tabs): looks for the site's icon once per session (`/favicon.ico`, touch icons, then the
    /// home page's and manifest's icons).
    pub fn warm(&self, page: &Url, done: fn()) {
        let Some(key) = favicons::key(page) else {
            return;
        };
        // At most a few fetches at once; a row skipped now is tried again on a later redraw.
        if self.pending.borrow().len() >= MAX_WARM_FETCHES {
            return;
        }
        if self.tried.borrow_mut().insert(key) {
            self.refresh(page, "[]", done);
        }
    }

    /// After a page loads: fetches its icon unless a fresh one is stored. `done` runs on the
    /// main thread once a new icon is stored.
    pub fn refresh(&self, page: &Url, links_json: &str, done: fn()) {
        let Some(key) = favicons::key(page) else {
            return;
        };
        if self.private
            || !matches!(page.scheme(), "http" | "https")
            || !self.disk.is_stale(&key, favicons::MAX_AGE)
            || !self.pending.borrow_mut().insert(key.clone())
        {
            return;
        }
        let links: Vec<IconLink> = serde_json::from_str(links_json).unwrap_or_default();
        let page = page.clone();
        let delivery = Delivery {
            owner: self.owner.get(),
            key,
            png: None,
            done,
        };
        std::thread::spawn(move || {
            let mut delivery = delivery; // whole struct, so its Drop always runs
            delivery.png = favicons::fetch_icon(&page, &links, &|b| {
                onyx_engine_webkit::image::icon_png(b, favicons::PIXELS)
            });
        });
    }

    fn store(&self, key: String, png: Option<Vec<u8>>, done: fn()) {
        self.pending.borrow_mut().remove(&key);
        let Some(png) = png else { return };
        let Some(image) = decode(&png) else { return };
        self.missing.borrow_mut().remove(&key);
        self.lru.borrow_mut().put(key.clone(), image);
        let disk = self.disk.clone();
        std::thread::spawn(move || {
            if let Err(e) = disk.put(&key, &png) {
                eprintln!("onyx: couldn't save a favicon: {e}");
            }
        });
        done();
    }
}

/// A stored icon, sized for a 16 pt row (the 64 px bitmap stays sharp at 2x).
fn decode(png: &[u8]) -> Option<Retained<NSImage>> {
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png))?;
    image.setSize(objc2_foundation::NSSize::new(16.0, 16.0));
    Some(image)
}

/// A warmed icon was stored: redraw the sidebars and the Library.
fn icon_arrived() {
    crate::features::sidebar::reload_soon();
    crate::features::library::icons_arrived();
}

/// A rounded tile in a colour taken from the host (never pink), with the host's first letter.
pub fn monogram(url: &Url, side: f64) -> Retained<NSImage> {
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_owned();
    // An address of numbers has no letter worth showing: a hash sign stands for "this machine
    // or network".
    let is_pdf = url.path().to_ascii_lowercase().ends_with(".pdf");
    let letter = if is_pdf {
        "PDF".to_owned()
    } else if host.is_empty() {
        // A blank or new tab has no site: a plain tile, not a question mark that looks like a broken icon.
        String::new()
    } else if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        "#".to_owned()
    } else {
        host.chars()
            .find(|c| c.is_alphanumeric())
            .map_or("?".to_owned(), |c| c.to_uppercase().to_string())
    };
    let no_host = host.is_empty();
    let hash = host
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    // Hues 0.05 to 0.75: orange through green, teal and blue to violet; the pinks are skipped.
    let hue = if is_pdf {
        0.0
    } else {
        0.05 + f64::from(hash % 100) / 100.0 * 0.70
    };
    let handler = RcBlock::new(move |bounds: NSRect| -> Bool {
        let tile = if no_host { 0.0 } else { 0.55 };
        NSColor::colorWithHue_saturation_brightness_alpha(
            hue,
            tile,
            if no_host { 0.45 } else { 0.62 },
            1.0,
        )
        .setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, side * 0.26, side * 0.26)
            .fill();
        // SAFETY: an immutable extern static.
        let font =
            NSFont::systemFontOfSize_weight(side * if is_pdf { 0.36 } else { 0.58 }, unsafe {
                NSFontWeightSemibold
            });
        let white = NSColor::whiteColor();
        // SAFETY: attribute-name statics are immutable; the values are an NSFont and an NSColor.
        let attrs = unsafe {
            NSDictionary::<NSString, AnyObject>::from_slices(
                &[NSFontAttributeName, NSForegroundColorAttributeName],
                &[&*font as &AnyObject, &*white as &AnyObject],
            )
        };
        let text = NSString::from_str(&letter);
        // SAFETY: the dictionary maps attribute names to valid values.
        let size = unsafe { text.sizeWithAttributes(Some(&attrs)) };
        // SAFETY: as above.
        unsafe {
            text.drawAtPoint_withAttributes(
                NSPoint::new(
                    (bounds.size.width - size.width) / 2.0,
                    (bounds.size.height - size.height) / 2.0,
                ),
                Some(&attrs),
            );
        }
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(side, side), false, &handler)
}
