//! Finding and operating Onyx's own controls from inside the process (what VoiceOver would do:
//! look up by label, then perform the control's action). No event is created.

use objc2::Message;
use objc2::rc::Retained;
use objc2_app_kit::{NSAccessibility, NSApplication, NSControl, NSView, NSWindow};

/// Every control under `root` with its accessibility label.
pub fn controls(root: &NSView) -> Vec<(String, Retained<NSControl>)> {
    let mut out = Vec::new();
    fn walk(v: &NSView, out: &mut Vec<(String, Retained<NSControl>)>) {
        if let Some(c) = v.downcast_ref::<NSControl>() {
            let label = c
                .accessibilityLabel()
                .map(|l| l.to_string())
                .unwrap_or_default();
            out.push((label, c.retain()));
        }
        for sub in v.subviews().iter() {
            walk(&sub, out);
        }
    }
    walk(root, &mut out);
    out
}

/// The first control whose label contains `needle` (case-insensitive).
pub fn find(root: &NSView, needle: &str) -> Option<Retained<NSControl>> {
    let n = needle.to_lowercase();
    controls(root)
        .into_iter()
        .find(|(l, _)| l.to_lowercase().contains(&n))
        .map(|(_, c)| c)
}

/// Presses the control (`performClick:`).
pub fn press(c: &NSControl) {
    // SAFETY: the control's own click action, on the main thread.
    unsafe { c.performClick(None) };
}

/// Onyx's visible windows (every window of this process).
pub fn windows() -> Vec<Retained<NSWindow>> {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return vec![];
    };
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .collect()
}

/// The window titled `title`.
pub fn window_titled(title: &str) -> Option<Retained<NSWindow>> {
    windows()
        .into_iter()
        .find(|w| w.title().to_string() == title)
}

thread_local! {
    /// While set, `mute_all_web_views` leaves the pages alone: a check of the mute itself needs
    /// a page that stays unmuted between two steps (its audio is paused first, so it stays silent).
    pub static MUTE_SUSPENDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Mutes every web view in every window (the welcome tour's page included).
pub fn mute_all_web_views() {
    if MUTE_SUSPENDED.get() {
        return;
    }
    fn walk(v: &NSView) {
        if let Some(w) = v.downcast_ref::<objc2_web_kit::WKWebView>() {
            onyx_engine_webkit::private::set_audio_muted(w, true);
        }
        for sub in v.subviews().iter() {
            walk(&sub);
        }
    }
    for w in windows() {
        if let Some(v) = w.contentView() {
            walk(&v);
        }
    }
}
