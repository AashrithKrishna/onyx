//! The Web Inspector: `isInspectable` is public API (macOS 13.3+); opening the inspector from
//! code needs a private selector, which lives in `private.rs`.

use objc2::runtime::NSObjectProtocol;
use objc2::sel;
use objc2_web_kit::WKWebView;

/// Lets Safari's Develop menu and `show` inspect this page.
pub fn set_inspectable(view: &WKWebView, on: bool) {
    if !view.respondsToSelector(sel!(setInspectable:)) {
        return; // before macOS 13.3
    }
    // SAFETY: a setter on a live WKWebView, on the main thread.
    unsafe { view.setInspectable(on) };
}

/// Opens the inspector for `view`. `false` when this macOS has no way to (the page is still
/// inspectable from Safari's Develop menu if `set_inspectable` was on).
pub fn show(view: &WKWebView) -> bool {
    crate::private::show_inspector(view)
}
