//! Favicons for sidebar rows: a decoded LRU over PNGs on disk, filled by fetching the icon a
//! page links to after it loads.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use dispatch2::DispatchQueue;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSImage;
use objc2_foundation::NSData;
use onyx_browser::favicons::{self, IconLink, Lru};
use onyx_store::favicons::FaviconDisk;
use url::Url;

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
        }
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

    /// For a row whose page hasn't loaded since its icon went missing (imported or sleeping
    /// tabs): fetches the site's `/favicon.ico` once per session.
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
        let Some(icon) = favicons::pick(&links, page) else {
            self.pending.borrow_mut().remove(&key);
            return;
        };
        std::thread::spawn(move || {
            let bytes = favicons::fetch(&icon);
            DispatchQueue::main().exec_async(move || {
                if let Some(b) = crate::features::window::normal() {
                    b.favicons().store(key, bytes, done);
                }
            });
        });
    }

    fn store(&self, key: String, bytes: Result<Vec<u8>, String>, done: fn()) {
        self.pending.borrow_mut().remove(&key);
        let png = bytes
            .ok()
            .and_then(|b| onyx_engine_webkit::image::icon_png(&b, favicons::PIXELS));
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
