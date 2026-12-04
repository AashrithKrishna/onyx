//! The only place private WebKit selectors are called. Each call is guarded
//! by `respondsToSelector:` and is a no-op (or `None`) when the selector is missing.

use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{msg_send, sel};
use objc2_web_kit::{WKWebView, WKWebpagePreferences};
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

#[cfg(test)]
mod tests {
    use super::*;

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
