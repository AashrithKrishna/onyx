//! The Dock tile plug-in: while Onyx is closed, the Dock draws the app icon finish the user
//! chose. It reads the PNG path Onyx wrote to its preferences and never writes anything; any
//! failure leaves the tile alone, so the bundle's own icon shows.

use std::path::{Path, PathBuf};

/// The largest PNG the plug-in will load.
pub const MAX_PNG: u64 = 8 * 1024 * 1024;
pub const DOMAIN: &str = "io.github.aashrithkrishna.onyx";

/// Where the plug-in reads Onyx's record (a preferences domain in the Dock).
pub trait Prefs {
    fn string(&self, key: &str) -> Option<String>;
}

/// The PNG to draw, when both keys are present.
pub fn read_record(prefs: &dyn Prefs) -> Option<PathBuf> {
    let png = prefs.string("pngPath")?;
    prefs.string("specKey")?;
    Some(PathBuf::from(png))
}

/// A readable file of at most `limit` bytes.
pub fn usable(path: &Path, limit: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= limit)
}

#[cfg(target_os = "macos")]
mod plugin {
    use std::ffi::c_void;

    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol};
    use objc2::{AllocAnyThread, ClassType, MainThreadMarker, define_class};
    use objc2_app_kit::{NSDockTile, NSDockTilePlugIn, NSImage, NSImageView};
    use objc2_foundation::NSString;

    use super::{DOMAIN, MAX_PNG, Prefs, read_record, usable};

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFPreferencesCopyAppValue(key: *const c_void, app: *const c_void) -> *mut c_void;
    }

    struct AppPrefs;

    impl Prefs for AppPrefs {
        fn string(&self, key: &str) -> Option<String> {
            let (k, app) = (NSString::from_str(key), NSString::from_str(DOMAIN));
            let ptr = |s: &NSString| (s as *const NSString).cast::<c_void>();
            // SAFETY: NSString is toll-free bridged to CFStringRef; the Copy result is +1 (or
            // null), so Retained takes that reference over.
            let value: Option<Retained<objc2::runtime::AnyObject>> =
                unsafe { Retained::from_raw(CFPreferencesCopyAppValue(ptr(&k), ptr(&app)).cast()) };
            Some(value?.downcast::<NSString>().ok()?.to_string())
        }
    }

    define_class!(
        /// The plug-in's principal class (`NSPrincipalClass` in its Info.plist).
        // SAFETY: NSObject may be subclassed; no ivars.
        #[unsafe(super(NSObject))]
        #[name = "OnyxDockTilePlugIn"]
        pub struct OnyxDockTilePlugIn;

        unsafe impl NSObjectProtocol for OnyxDockTilePlugIn {}

        unsafe impl NSDockTilePlugIn for OnyxDockTilePlugIn {
            #[unsafe(method(setDockTile:))]
            fn set_dock_tile(&self, tile: Option<&NSDockTile>) {
                if let Some(tile) = tile {
                    draw(tile);
                }
            }
        }
    );

    fn draw(tile: &NSDockTile) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(path) = read_record(&AppPrefs).filter(|p| usable(p, MAX_PNG)) else {
            return;
        };
        let Some(image) = NSImage::initWithContentsOfFile(
            NSImage::alloc(),
            &NSString::from_str(&path.to_string_lossy()),
        ) else {
            return;
        };
        let view = NSImageView::imageViewWithImage(&image, mtm);
        tile.setContentView(Some(&view));
        tile.display();
    }

    /// Registers the class when the Dock loads the bundle, before it looks the class up by name.
    extern "C" fn register() {
        let _ = OnyxDockTilePlugIn::class();
    }

    // SAFETY: `__mod_init_func` holds plain `extern "C" fn()` initialisers that dyld runs once
    // at load; `register` takes no arguments and only registers an Objective-C class.
    #[used]
    #[unsafe(link_section = "__DATA,__mod_init_func")]
    static REGISTER: extern "C" fn() = register;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Fake(HashMap<&'static str, &'static str>);

    impl Prefs for Fake {
        fn string(&self, key: &str) -> Option<String> {
            self.0.get(key).map(|s| (*s).to_string())
        }
    }

    #[test]
    fn read_record_returns_path_when_both_keys_present() {
        let p = Fake(HashMap::from([
            ("pngPath", "/x/gold-navy.png"),
            ("specKey", "gold-navy"),
        ]));
        assert_eq!(read_record(&p), Some(PathBuf::from("/x/gold-navy.png")));
    }

    #[test]
    fn missing_key_returns_none() {
        assert_eq!(
            read_record(&Fake(HashMap::from([("pngPath", "/x.png")]))),
            None
        );
        assert_eq!(read_record(&Fake(HashMap::from([("specKey", "a")]))), None);
    }

    #[test]
    fn oversized_or_nonexistent_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.png");
        std::fs::write(&f, [0u8; 100]).unwrap();
        assert!(usable(&f, 100));
        assert!(!usable(&f, 99));
        assert!(!usable(&dir.path().join("missing.png"), MAX_PNG));
        assert!(!usable(dir.path(), MAX_PNG));
    }

    #[test]
    fn plist_has_principal_class_and_bundle_id() {
        let p: plist::Dictionary =
            plist::from_file(Path::new(env!("CARGO_MANIFEST_DIR")).join("Info.plist")).unwrap();
        let s = |k: &str| p.get(k).and_then(|v| v.as_string()).map(str::to_string);
        assert_eq!(s("NSPrincipalClass").as_deref(), Some("OnyxDockTilePlugIn"));
        assert_eq!(
            s("CFBundleIdentifier").as_deref(),
            Some("io.github.aashrithkrishna.onyx.docktile")
        );
        assert_eq!(s("CFBundlePackageType").as_deref(), Some("BNDL"));
    }
}
