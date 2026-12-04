//! Is Onyx the default browser, and asking macOS to make it so. The request runs only when the
//! user chooses it (the Onyx menu, or the Settings button): never at launch or in the
//! background. macOS shows its own confirmation, which the user answers.

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString, NSURL};

use crate::context::AppContext;

pub const BUNDLE_ID: &str = "io.github.aashrithkrishna.onyx";

/// The menu action that asks.
pub const ACTION: &str = "little.default_browser";

/// Whether the default browser's bundle identifier is ours.
pub fn is_default_id(default: Option<&str>) -> bool {
    default.is_some_and(|id| id.eq_ignore_ascii_case(BUNDLE_ID))
}

/// The bundle identifier of the app macOS opens `https://` links with (no network).
pub fn is_default() -> bool {
    let url = NSURL::URLWithString(&NSString::from_str("https://example.com"));
    let app = url.and_then(|u| NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&u));
    let id = app
        .and_then(|a| NSBundle::bundleWithURL(&a))
        .and_then(|b| b.bundleIdentifier())
        .map(|s| s.to_string());
    is_default_id(id.as_deref())
}

/// Asks macOS (through step 11's request, which checks `Info.plist` first).
pub fn request(_cx: &AppContext) {
    crate::features::import_tour::welcome::default_browser::request();
}

/// Runs `request` only for this feature's own action.
pub fn on_action(action: &str, request: impl FnOnce()) -> bool {
    if action == ACTION {
        request();
        true
    } else {
        false
    }
}

/// The menu item's title.
pub fn menu_title(is_default: bool) -> &'static str {
    if is_default {
        "Onyx is your default browser"
    } else {
        "Set Onyx as default browser"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn default_check_compares_bundle_ids() {
        assert!(is_default_id(Some(BUNDLE_ID)));
        assert!(is_default_id(Some("IO.GitHub.AashrithKrishna.Onyx")));
        assert!(!is_default_id(Some("com.apple.Safari")));
        assert!(!is_default_id(None));
        assert_eq!(menu_title(true), "Onyx is your default browser");
        assert_eq!(menu_title(false), "Set Onyx as default browser");
    }

    #[test]
    fn request_never_runs_at_install() {
        // Only the menu action asks; nothing a launch or a settings change sends does.
        let calls = Cell::new(0);
        for a in [
            "little.new",
            "settings.changed:little.hotkey",
            "install",
            "fonts.changed",
            "",
        ] {
            assert!(!on_action(a, || calls.set(calls.get() + 1)), "{a}");
        }
        assert_eq!(calls.get(), 0);
        assert!(on_action(ACTION, || calls.set(calls.get() + 1)));
        assert_eq!(calls.get(), 1);
    }
}
