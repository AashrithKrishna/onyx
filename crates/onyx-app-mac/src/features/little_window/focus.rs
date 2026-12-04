//! The app the user came from: captured when the Little window opens, and activated again
//! when it closes if `should_return_focus` says so.

use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use onyx_browser::little::{PreviousApp, should_return_focus};

fn own_pid() -> i32 {
    std::process::id() as i32
}

/// The front app now, or `None` when it is Onyx itself.
pub fn capture() -> Option<PreviousApp> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    (pid != own_pid()).then(|| PreviousApp {
        pid,
        bundle_id: app.bundleIdentifier().map(|b| b.to_string()),
    })
}

fn running(pid: i32) -> Option<objc2::rc::Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
}

/// Gives focus back to `prev` if the rules allow it.
pub fn restore(
    prev: Option<&PreviousApp>,
    panel_was_key: bool,
    promoted: bool,
    another_onyx_window_key: bool,
) {
    let app = prev.and_then(|p| running(p.pid));
    if !should_return_focus(
        prev,
        own_pid(),
        app.is_some(),
        panel_was_key,
        promoted,
        another_onyx_window_key,
    ) {
        return;
    }
    if let Some(app) = app {
        #[allow(deprecated, reason = "the only option that works from a non-activating panel")]
        app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
    }
}
