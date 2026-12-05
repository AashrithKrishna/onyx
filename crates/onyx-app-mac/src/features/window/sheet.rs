//! Alerts and file panels as sheets on a window, so nothing freezes the other windows. With no
//! window to attach to (startup, headless) they fall back to the blocking form.

use std::cell::Cell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSAlert, NSApplication, NSModalResponseOK, NSSavePanel, NSWindow};

/// The window a sheet goes on: the key window, else the main one, else the front browser.
fn parent(mtm: objc2::MainThreadMarker) -> Option<Retained<NSWindow>> {
    let app = NSApplication::sharedApplication(mtm);
    // Not a popover or panel: those cannot host a sheet well.
    app.keyWindow()
        .filter(|w| w.canBecomeMainWindow())
        .or_else(|| app.mainWindow())
        .or_else(|| super::browser().map(|b| b.window.clone()))
}

/// Shows `alert` as a sheet; `done` gets the button's response (`NSAlertFirstButtonReturn`...).
pub(crate) fn alert(
    alert: &NSAlert,
    mtm: objc2::MainThreadMarker,
    done: impl FnOnce(isize) + 'static,
) {
    match parent(mtm) {
        Some(window) => alert_on(alert, &window, done),
        None => done(alert.runModal()),
    }
}

/// [`alert`] on a given window (a floating editor panel, say).
pub(crate) fn alert_on(alert: &NSAlert, window: &NSWindow, done: impl FnOnce(isize) + 'static) {
    let done = Cell::new(Some(done));
    let handler = RcBlock::new(move |response: isize| {
        if let Some(done) = done.take() {
            done(response);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(window, Some(&handler));
}

/// Shows an open or save panel as a sheet; `done(true)` when the person chose.
pub(crate) fn panel(
    panel: &NSSavePanel,
    mtm: objc2::MainThreadMarker,
    done: impl FnOnce(bool) + 'static,
) {
    let Some(window) = parent(mtm) else {
        return done(panel.runModal() == NSModalResponseOK);
    };
    let done = Cell::new(Some(done));
    let handler = RcBlock::new(move |response: isize| {
        if let Some(done) = done.take() {
            done(response == NSModalResponseOK);
        }
    });
    panel.beginSheetModalForWindow_completionHandler(&window, &handler);
}

/// A one-button notice as a sheet.
pub(crate) fn notice(mtm: objc2::MainThreadMarker, title: &str, detail: Option<&str>) {
    let a = NSAlert::new(mtm);
    a.setMessageText(&objc2_foundation::NSString::from_str(title));
    if let Some(d) = detail {
        a.setInformativeText(&objc2_foundation::NSString::from_str(d));
    }
    alert(&a, mtm, |_| {});
}
