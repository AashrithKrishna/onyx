//! Sheets for what a page asks for itself: JavaScript dialogs and the file picker. The engine
//! asks through `PageHost`; every reply is called exactly once, `None` when there is no window.
//! shortcut: a sheet opens on the key window even when the asking tab is in the background;
//! queue it until that tab is shown if a page's stray alert becomes a nuisance.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSModalResponseOK, NSOpenPanel,
    NSTextField, NSWindow,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_engine::{FilePick, JsDialog, JsDialogKind};

/// A page can send a message as long as it likes; a sheet shows this much of it.
const MESSAGE_LIMIT: usize = 2000;

fn key_window() -> Option<(MainThreadMarker, Retained<NSWindow>)> {
    let mtm = MainThreadMarker::new()?;
    // No key window (the user is in another app): the front browser window holds the sheet until
    // they come back, as in any Mac app, instead of the page getting an instant Cancel.
    // Every window hidden or minimised: the browser window still holds the sheet (shown when the
    // window comes back), never an instant Cancel for the page.
    let window = crate::features::window::sheet::parent(mtm)
        .or_else(|| crate::features::window::browser().map(|b| b.window.clone()))?;
    Some((mtm, window))
}

type Once<T> = Rc<Cell<Option<Box<dyn FnOnce(T)>>>>;

/// Wraps a reply so the AppKit block (an `Fn`) can call it once.
fn once<T: 'static>(reply: Box<dyn FnOnce(T)>) -> Once<T> {
    Rc::new(Cell::new(Some(reply)))
}

pub fn js_dialog(req: JsDialog, reply: Box<dyn FnOnce(Option<String>)>) {
    let Some((mtm, window)) = key_window() else {
        return reply(None);
    };
    let alert = NSAlert::new(mtm);
    let who = if req.origin.is_empty() {
        "This page"
    } else {
        &req.origin
    };
    alert.setMessageText(&NSString::from_str(&format!("{who} says")));
    let message: String = req.message.chars().take(MESSAGE_LIMIT).collect();
    alert.setInformativeText(&NSString::from_str(&message));
    let mut field = None;
    if let JsDialogKind::Prompt { default } = &req.kind {
        let f = NSTextField::textFieldWithString(&NSString::from_str(default), mtm);
        f.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(280.0, 24.0)));
        f.setAccessibilityLabel(Some(&NSString::from_str("Your answer")));
        alert.setAccessoryView(Some(&f));
        alert.window().setInitialFirstResponder(Some(&f));
        field = Some(f);
    }
    let titles: &[&str] = if req.kind == JsDialogKind::Alert {
        &["OK"]
    } else {
        &["OK", "Cancel"]
    };
    for title in titles {
        let b = alert.addButtonWithTitle(&NSString::from_str(title));
        b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    }
    let reply = once(reply);
    let handler = RcBlock::new(move |response: isize| {
        let Some(reply) = reply.take() else { return };
        let ok = response == NSAlertFirstButtonReturn;
        reply(ok.then(|| {
            field
                .as_ref()
                .map(|f| f.stringValue().to_string())
                .unwrap_or_default()
        }));
    });
    alert.beginSheetModalForWindow_completionHandler(&window, Some(&handler));
}

pub fn pick_files(req: FilePick, reply: Box<dyn FnOnce(Option<Vec<PathBuf>>)>) {
    let Some((mtm, window)) = key_window() else {
        return reply(None);
    };
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setAllowsMultipleSelection(req.multiple);
    panel.setCanChooseDirectories(req.directories);
    panel.setCanChooseFiles(!req.directories);
    let reply = once(reply);
    let shown = panel.clone();
    let handler = RcBlock::new(move |response: isize| {
        let Some(reply) = reply.take() else { return };
        if response != NSModalResponseOK {
            return reply(None);
        }
        let paths = shown
            .URLs()
            .iter()
            .filter_map(|u| u.path())
            .map(|p| PathBuf::from(p.to_string()))
            .collect();
        reply(Some(paths));
    });
    panel.beginSheetModalForWindow_completionHandler(&window, &handler);
}
