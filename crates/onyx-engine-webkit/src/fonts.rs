//! Website fonts through `WKPreferences`: the family setters are private (`private.rs`),
//! the minimum size is public API.

use std::sync::RwLock;

use objc2::MainThreadMarker;
use objc2_web_kit::WKPreferences;
use onyx_engine::WebFonts;

use crate::private;

/// WebKit's own macOS defaults, restored when a setting goes back to "system".
const STANDARD: &str = "Times";
const SERIF: &str = "Times";
const SANS: &str = "Helvetica";
const FIXED: &str = "Courier";

static CURRENT: RwLock<Option<WebFonts>> = RwLock::new(None);

/// The fonts every new page starts with.
pub fn current() -> WebFonts {
    CURRENT
        .read()
        .ok()
        .and_then(|c| c.clone())
        .unwrap_or_default()
}

pub fn set_current(fonts: &WebFonts) {
    if let Ok(mut c) = CURRENT.write() {
        *c = Some(fonts.clone());
    }
}

/// Applies `fonts` to `prefs`; a selector this macOS lacks is skipped.
pub fn apply(prefs: &WKPreferences, fonts: &WebFonts) {
    let or = |v: &Option<String>, d: &'static str| v.clone().unwrap_or_else(|| d.to_string());
    private::set_standard_font_family(prefs, &or(&fonts.standard, STANDARD));
    private::set_serif_font_family(prefs, &or(&fonts.serif, SERIF));
    private::set_sans_serif_font_family(prefs, &or(&fonts.sans, SANS));
    private::set_fixed_font_family(prefs, &or(&fonts.fixed, FIXED));
    private::set_default_font_size(prefs, fonts.default_size as usize);
    private::set_default_fixed_font_size(prefs, fonts.fixed_size as usize);
    // SAFETY: public setter on the main thread.
    unsafe { prefs.setMinimumFontSize(f64::from(fonts.minimum_size)) };
}

/// The private selectors this macOS lacks, so Settings can disable their controls.
pub fn unsupported(mtm: MainThreadMarker) -> Vec<&'static str> {
    // SAFETY: initialiser on the main thread.
    let prefs = unsafe { WKPreferences::new(mtm) };
    private::missing_font_selectors(&prefs)
}
