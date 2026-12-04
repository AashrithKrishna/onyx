//! The only place private WebKit selectors are called. Each call is guarded
//! by `respondsToSelector:` and is a no-op (or `None`) when the selector is missing.

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{msg_send, sel};
use objc2_foundation::NSString;
use objc2_web_kit::{WKPreferences, WKWebView, WKWebpagePreferences};
use onyx_engine::Autoplay;

/// Starts the first web content process early so the first load is faster.
pub fn warm_initial_process(view: &WKWebView) {
    // The plan targets the process pool; its deprecation only means multiple pools no longer differ.
    #[allow(deprecated)]
    // SAFETY: property getters on a live WKWebView.
    let pool = unsafe { view.configuration().processPool() };
    if pool.respondsToSelector(sel!(_warmInitialProcess)) {
        // SAFETY: guarded by respondsToSelector above; `_warmInitialProcess`
        // takes no arguments and returns void.
        let () = unsafe { msg_send![&*pool, _warmInitialProcess] };
    }
}

/// The PID of the WebContent process drawing this view; `None` before it has one.
pub fn web_process_identifier(view: &WKWebView) -> Option<i32> {
    if !view.respondsToSelector(sel!(_webProcessIdentifier)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_webProcessIdentifier` takes no arguments and
    // returns a pid_t.
    let pid: libc::pid_t = unsafe { msg_send![view, _webProcessIdentifier] };
    (pid > 0).then_some(pid)
}

/// Whether the page is playing sound right now.
pub fn is_playing_audio(view: &WKWebView) -> Option<bool> {
    if !view.respondsToSelector(sel!(_isPlayingAudio)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_isPlayingAudio` takes no arguments and returns BOOL.
    let playing: bool = unsafe { msg_send![view, _isPlayingAudio] };
    Some(playing)
}

/// Whether the page is capturing the screen or a window.
pub fn is_capturing_display(view: &WKWebView) -> Option<bool> {
    if !view.respondsToSelector(sel!(_displayCaptureState)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_displayCaptureState` takes no arguments and
    // returns an NSInteger enum where 0 means none.
    let state: isize = unsafe { msg_send![view, _displayCaptureState] };
    Some(state != 0)
}

/// One private `WKPreferences` setter taking an `NSString`: `true` when it ran.
macro_rules! string_pref {
    ($name:ident, $sel:ident) => {
        pub fn $name(prefs: &WKPreferences, value: &str) -> bool {
            if !prefs.respondsToSelector(sel!($sel:)) {
                return false;
            }
            let value = NSString::from_str(value);
            // SAFETY: guarded by respondsToSelector; the setter takes one NSString (copied)
            // and returns void. Called on the thread that owns the preferences.
            let () = unsafe { msg_send![prefs, $sel: &*value] };
            true
        }
    };
}

/// One private `WKPreferences` setter taking an `NSUInteger`: `true` when it ran.
macro_rules! size_pref {
    ($name:ident, $sel:ident) => {
        pub fn $name(prefs: &WKPreferences, value: usize) -> bool {
            if !prefs.respondsToSelector(sel!($sel:)) {
                return false;
            }
            // SAFETY: guarded by respondsToSelector; the setter takes one NSUInteger and
            // returns void.
            let () = unsafe { msg_send![prefs, $sel: value] };
            true
        }
    };
}

string_pref!(set_standard_font_family, _setStandardFontFamily);
string_pref!(set_serif_font_family, _setSerifFontFamily);
string_pref!(set_sans_serif_font_family, _setSansSerifFontFamily);
string_pref!(set_fixed_font_family, _setFixedPitchFontFamily);
size_pref!(set_default_font_size, _setDefaultFontSize);
size_pref!(set_default_fixed_font_size, _setDefaultFixedPitchFontSize);

/// The private font selectors this macOS lacks, by name.
pub fn missing_font_selectors(prefs: &WKPreferences) -> Vec<&'static str> {
    [
        (sel!(_setStandardFontFamily:), "_setStandardFontFamily:"),
        (sel!(_setSerifFontFamily:), "_setSerifFontFamily:"),
        (sel!(_setSansSerifFontFamily:), "_setSansSerifFontFamily:"),
        (sel!(_setFixedPitchFontFamily:), "_setFixedPitchFontFamily:"),
        (sel!(_setDefaultFontSize:), "_setDefaultFontSize:"),
        (
            sel!(_setDefaultFixedPitchFontSize:),
            "_setDefaultFixedPitchFontSize:",
        ),
    ]
    .into_iter()
    .filter(|(s, _)| !prefs.respondsToSelector(*s))
    .map(|(_, n)| n)
    .collect()
}

/// `_WKWebsiteAutoplayPolicy`: 0 default, 2 allow without sound, 3 deny.
fn autoplay_value(policy: Autoplay) -> isize {
    match policy {
        Autoplay::AllowAll => 0,
        Autoplay::StopMediaWithSound => 2,
        Autoplay::Never => 3,
    }
}

/// Sets a navigation's autoplay policy; a no-op where WebKit lacks the selector.
pub fn set_autoplay_policy(prefs: &WKWebpagePreferences, policy: Autoplay) {
    send_autoplay(prefs, autoplay_value(policy));
}

/// The autoplay value set on `prefs`, where WebKit has the getter.
pub fn autoplay_policy(prefs: &WKWebpagePreferences) -> Option<isize> {
    if !prefs.respondsToSelector(sel!(_autoplayPolicy)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_autoplayPolicy` takes no arguments and returns
    // an NSInteger enum.
    Some(unsafe { msg_send![prefs, _autoplayPolicy] })
}

fn send_autoplay(obj: &NSObject, value: isize) {
    if obj.respondsToSelector(sel!(_setAutoplayPolicy:)) {
        // SAFETY: guarded by respondsToSelector; `_setAutoplayPolicy:` takes an NSInteger enum
        // and returns void.
        let () = unsafe { msg_send![obj, _setAutoplayPolicy: value] };
    }
}

/// Opens the Web Inspector for `view`; `false` where WebKit lacks the private selectors.
pub fn show_inspector(view: &WKWebView) -> bool {
    show_inspector_of(view)
}

fn show_inspector_of(obj: &NSObject) -> bool {
    if !obj.respondsToSelector(sel!(_inspector)) {
        return false;
    }
    // SAFETY: guarded by respondsToSelector; `_inspector` takes no arguments and returns an
    // optional `_WKInspector` object (unretained getter, retained by the Retained wrapper).
    let inspector: Option<Retained<NSObject>> = unsafe { msg_send![obj, _inspector] };
    let Some(inspector) = inspector else {
        return false;
    };
    if !inspector.respondsToSelector(sel!(show)) {
        return false;
    }
    // SAFETY: guarded by respondsToSelector; `-[_WKInspector show]` takes no arguments and
    // returns void.
    let () = unsafe { msg_send![&*inspector, show] };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_inspector_selector_is_a_no_op() {
        assert!(!show_inspector_of(&NSObject::new()));
    }

    #[test]
    fn autoplay_policy_values() {
        assert_eq!(autoplay_value(Autoplay::AllowAll), 0);
        assert_eq!(autoplay_value(Autoplay::StopMediaWithSound), 2);
        assert_eq!(autoplay_value(Autoplay::Never), 3);
    }

    #[test]
    fn missing_selector_is_a_no_op() {
        send_autoplay(&NSObject::new(), 3);
    }
}
