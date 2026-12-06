//! Bundled-family registration (only the families a setting uses) and the installed-family
//! list (on a background thread, only when a picker asks, cached for the session).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSString, NSURL};
use onyx_core::fonts::FontSettings;

/// kCTFontManagerScopeProcess.
const SCOPE_PROCESS: u32 = 1;

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerRegisterFontsForURL(url: *const NSURL, scope: u32, error: *mut *mut c_void)
    -> u8;
    fn CTFontManagerCopyAvailableFontFamilyNames() -> *mut NSArray<NSString>;
}

/// What runs with the installed family list.
type Done = Box<dyn FnOnce(Vec<String>)>;

thread_local! {
    static REGISTERED: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
    static WAITING: RefCell<HashMap<u64, Done>> =
        RefCell::new(HashMap::new());
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

static INSTALLED: OnceLock<Vec<String>> = OnceLock::new();

/// `Contents/Resources/Fonts`, or the source tree's `resources/fonts` in a dev build.
pub fn fonts_dir() -> PathBuf {
    let upper = crate::features::settings_ui::resource("Fonts", "fonts");
    // A bundle made before the folder was named `Fonts` (or a case-sensitive volume) has `fonts`.
    let lower = crate::features::settings_ui::resource("fonts", "fonts");
    if upper.is_dir() || !lower.is_dir() { upper } else { lower }
}

/// Calls `register` once per file of each family in use not yet in `done`.
pub fn register_with(
    settings: &FontSettings,
    dir: &Path,
    done: &mut HashSet<&'static str>,
    register: &mut dyn FnMut(&Path) -> bool,
) {
    for family in settings.families_in_use() {
        if !done.insert(family.slug) {
            continue;
        }
        for file in family.files {
            let path = dir.join(family.slug).join(file);
            if !path.is_file() {
                eprintln!("onyx: font file missing: {}", path.display());
            } else if !register(&path) {
                eprintln!("onyx: couldn't register font {}", path.display());
            }
        }
    }
}

fn register_file(path: &Path) -> bool {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    // SAFETY: NSURL is toll-free bridged to CFURLRef; a null error pointer is allowed.
    unsafe { CTFontManagerRegisterFontsForURL(&*url, SCOPE_PROCESS, std::ptr::null_mut()) != 0 }
}

/// Registers, for this process only, the bundled families `settings` uses.
pub fn register_in_use(settings: &FontSettings) {
    let dir = fonts_dir();
    REGISTERED.with(|r| register_with(settings, &dir, &mut r.borrow_mut(), &mut register_file));
}

fn copy_installed() -> Vec<String> {
    // SAFETY: a Copy function: we own the returned CFArray of CFStrings (toll-free bridged).
    let raw = unsafe { CTFontManagerCopyAvailableFontFamilyNames() };
    // SAFETY: `raw` is +1 (or null), so Retained takes that reference over.
    let Some(array) = (unsafe { Retained::from_raw(raw) }) else {
        return Vec::new();
    };
    let mut names: Vec<String> = array
        .iter()
        .map(|s| s.to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

/// The installed families, sorted; `done` runs on the main thread.
pub fn available_families(done: Box<dyn FnOnce(Vec<String>)>) {
    if let Some(list) = INSTALLED.get() {
        return done(list.clone());
    }
    let id = NEXT.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    WAITING.with(|w| w.borrow_mut().insert(id, done));
    std::thread::spawn(move || {
        let list = INSTALLED.get_or_init(copy_installed).clone();
        DispatchQueue::main().exec_async(move || {
            if let Some(done) = WAITING.with(|w| w.borrow_mut().remove(&id)) {
                done(list);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::fonts::{BUNDLED, FontChoice};

    fn source_fonts() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/fonts")
    }

    #[test]
    fn register_in_use_registers_each_slug_once() {
        let dir = tempfile::tempdir().unwrap();
        for f in ["Inter", "Literata"] {
            let b = onyx_core::fonts::bundled(f).unwrap();
            std::fs::create_dir_all(dir.path().join(b.slug)).unwrap();
            for file in b.files {
                std::fs::write(dir.path().join(b.slug).join(file), b"x").unwrap();
            }
        }
        let mut s = FontSettings {
            ui: FontChoice::Family("Inter".into()),
            url_bar: FontChoice::Family("Inter".into()),
            ..Default::default()
        };
        s.web.serif = FontChoice::Family("Literata".into());
        let mut calls = Vec::new();
        let mut done = HashSet::new();
        let mut rec = |p: &Path| {
            calls.push(p.to_path_buf());
            true
        };
        register_with(&s, dir.path(), &mut done, &mut rec);
        register_with(&s, dir.path(), &mut done, &mut rec);
        let files = BUNDLED[0].files.len() + onyx_core::fonts::bundled("Literata").unwrap().files.len();
        assert_eq!(calls.len(), files);
    }

    #[test]
    fn missing_font_file_is_skipped() {
        let s = FontSettings {
            ui: FontChoice::Family("Geist".into()),
            ..Default::default()
        };
        let mut n = 0;
        register_with(&s, Path::new("/nonexistent"), &mut HashSet::new(), &mut |_| {
            n += 1;
            true
        });
        assert_eq!(n, 0);
    }

    /// Every bundled family ships its files and its OFL text, 8 MB at most in all.
    #[test]
    fn bundled_files_exist_with_ofl_text_under_8_mb() {
        let mut total = 0;
        for b in BUNDLED {
            let dir = source_fonts().join(b.slug);
            assert!(dir.join("OFL.txt").is_file(), "{}: OFL.txt", b.slug);
            for f in b.files {
                let meta = std::fs::metadata(dir.join(f)).unwrap_or_else(|_| panic!("{}/{f}", b.slug));
                total += meta.len();
            }
        }
        assert!(total <= 8 * 1024 * 1024, "{total} bytes");
    }
}
