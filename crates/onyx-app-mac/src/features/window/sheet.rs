//! Alerts and file panels as sheets on a window, so nothing freezes the other windows. With no
//! window to attach to (startup, headless) they fall back to the blocking form.

use std::cell::Cell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{ClassType, MainThreadOnly};
use objc2_app_kit::{NSAlert, NSApplication, NSModalResponseOK, NSSavePanel, NSWindow};
use objc2_foundation::NSObjectProtocol;

fn class_name(w: &NSWindow) -> String {
    objc2::runtime::AnyObject::class(w)
        .name()
        .to_string_lossy()
        .into_owned()
}

/// This app's visible windows on the current Space, front to back.
fn ordered_windows(mtm: objc2::MainThreadMarker) -> Vec<Retained<NSWindow>> {
    let app = NSApplication::sharedApplication(mtm);
    let numbers =
        NSWindow::windowNumbersWithOptions(objc2_app_kit::NSWindowNumberListOptions(0), mtm);
    numbers
        .iter()
        .flat_map(|a| a.iter())
        .filter_map(|n| app.windowWithWindowNumber(n.integerValue()))
        .collect()
}

/// Whether `w` can carry a sheet: on screen (not closed, hidden or minimised), not itself a
/// sheet, not a popover. A sheet on any other window would be invisible, and a quit warning
/// waiting on it would hang the app.
fn hosts_sheet(w: &NSWindow) -> bool {
    w.isVisible() && !w.isMiniaturized() && !w.isSheet() && !class_name(w).contains("Popover")
}

/// Onyx's own floating panels (the Little window, the Boost editor): windows of their own
/// that hold the person's attention while they are up.
fn is_floating_panel(w: &NSWindow) -> bool {
    // canBecomeKeyWindow leaves out tooltip and other passive panels.
    hosts_sheet(w) && w.isKindOfClass(objc2_app_kit::NSPanel::class()) && w.canBecomeKeyWindow()
}

/// The window an alert raised from `default` (a browser window) belongs on: the frontmost
/// floating panel while one is up (the Little window the question came from), else `default`.
pub(crate) fn window_for(default: &NSWindow) -> Retained<NSWindow> {
    let front = ordered_windows(default.mtm())
        .into_iter()
        .find(|w| hosts_sheet(w));
    match front {
        Some(w) if is_floating_panel(&w) => w,
        _ => objc2::Message::retain(default),
    }
}

/// The window a sheet goes on: the key window if it can carry one (a floating panel counts),
/// else the frontmost window that can, else the main one, else the front browser.
pub(crate) fn parent(mtm: objc2::MainThreadMarker) -> Option<Retained<NSWindow>> {
    let app = NSApplication::sharedApplication(mtm);
    app.keyWindow()
        .filter(|w| hosts_sheet(w) && (w.canBecomeMainWindow() || is_floating_panel(w)))
        .or_else(|| {
            ordered_windows(mtm)
                .into_iter()
                .find(|w| is_floating_panel(w))
        })
        .or_else(|| app.mainWindow().filter(|w| hosts_sheet(w)))
        .or_else(|| {
            super::browser()
                .map(|b| b.window.clone())
                .filter(|w| hosts_sheet(w))
        })
        .or_else(|| ordered_windows(mtm).into_iter().find(|w| hosts_sheet(w)))
}

/// With no window to carry a sheet the question is asked app-modally, on screen.
fn bring_forward(mtm: objc2::MainThreadMarker) {
    NSApplication::sharedApplication(mtm).activate();
}

/// Shows `alert` as a sheet; `done` gets the button's response (`NSAlertFirstButtonReturn`...).
pub(crate) fn alert(
    alert: &NSAlert,
    mtm: objc2::MainThreadMarker,
    done: impl FnOnce(isize) + 'static,
) {
    match parent(mtm) {
        Some(window) => alert_on(alert, &window, done),
        None => {
            super::assert_modal_ok("an alert");
            bring_forward(alert.mtm());
            done(alert.runModal())
        }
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
        super::assert_modal_ok("a file panel");
        bring_forward(mtm);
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
