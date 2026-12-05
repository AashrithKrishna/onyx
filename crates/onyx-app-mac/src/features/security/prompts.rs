//! Sheets that ask before something risky: camera and microphone, a dangerous download, and a
//! page that wants to download many files. The first button is the default (Return), and it
//! is always the safe answer.

use std::cell::Cell;

use block2::RcBlock;
use objc2::MainThreadOnly;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertSecondButtonReturn, NSControlStateValueOn, NSModalResponseOK,
    NSSavePanel, NSWindow,
};
use objc2_foundation::{NSString, NSURL};
use std::path::{Path, PathBuf};

/// The user's answer to a camera or microphone prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureAnswer {
    pub allow: bool,
    pub remember: bool,
}

/// Button titles in order; the first is the default.
pub const CAPTURE_BUTTONS: [&str; 2] = ["Don't allow", "Allow"];
pub const DOWNLOAD_BUTTONS: [&str; 2] = ["Cancel", "Download"];
pub const MORE_DOWNLOADS_BUTTONS: [&str; 2] = ["Don't allow", "Allow"];
pub const REMEMBER: &str = "Remember for this site";

/// Shows a sheet with `buttons` (safe one first); `reply(true)` when the second is chosen.
fn sheet(
    window: &NSWindow,
    title: &str,
    detail: &str,
    buttons: [&str; 2],
    remember: bool,
    reply: Box<dyn FnOnce(bool, bool)>,
) {
    let alert = NSAlert::new(window.mtm());
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(detail));
    for b in buttons {
        alert.addButtonWithTitle(&NSString::from_str(b));
    }
    if remember {
        alert.setShowsSuppressionButton(true);
        if let Some(check) = alert.suppressionButton() {
            check.setTitle(&NSString::from_str(REMEMBER));
            check.setAccessibilityLabel(Some(&NSString::from_str(REMEMBER)));
        }
    }
    let reply = Cell::new(Some(reply));
    let shown = alert.clone();
    let handler = RcBlock::new(move |response: isize| {
        let yes = response == NSAlertSecondButtonReturn;
        let keep = shown
            .suppressionButton()
            .is_some_and(|b| b.state() == NSControlStateValueOn);
        if let Some(r) = reply.take() {
            r(yes, keep);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(window, Some(&handler));
}

/// "Allow", "Don't allow" (default) and a "Remember for this site" checkbox, off by default.
pub fn ask_capture(
    window: &NSWindow,
    title: &str,
    detail: &str,
    reply: Box<dyn FnOnce(CaptureAnswer)>,
) {
    sheet(
        window,
        title,
        detail,
        CAPTURE_BUTTONS,
        true,
        Box::new(move |allow, remember| reply(CaptureAnswer { allow, remember })),
    );
}

/// A file type that can run code: "Download" or "Cancel" (default).
pub fn confirm_download(window: &NSWindow, title: &str, detail: &str, reply: Box<dyn FnOnce(bool)>) {
    sheet(
        window,
        title,
        detail,
        DOWNLOAD_BUTTONS,
        false,
        Box::new(move |yes, _| reply(yes)),
    );
}

/// The page started another download without a click.
pub fn allow_more_downloads(window: &NSWindow, host: &str, reply: Box<dyn FnOnce(bool)>) {
    sheet(
        window,
        &format!("Allow {host} to download multiple files?"),
        "The site is trying to download several files at once.",
        MORE_DOWNLOADS_BUTTONS,
        false,
        Box::new(move |yes, _| reply(yes)),
    );
}

/// "Ask where to save each file": a save sheet starting in `dir` with `file`'s name. `reply`
/// gets the chosen path, or `None` on cancel. A file the user agrees to replace is removed
/// first, because a download needs a free path.
pub fn choose_destination(
    window: &NSWindow,
    file: &str,
    dir: &Path,
    reply: Box<dyn FnOnce(Option<PathBuf>)>,
) {
    let panel = NSSavePanel::savePanel(window.mtm());
    panel.setNameFieldStringValue(&NSString::from_str(file));
    panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(
        &dir.to_string_lossy(),
    ))));
    panel.setCanCreateDirectories(true);
    panel.setMessage(Some(&NSString::from_str("Choose where to save the file")));
    let reply = Cell::new(Some(reply));
    let shown = panel.clone();
    let handler = RcBlock::new(move |response: isize| {
        let path = (response == NSModalResponseOK)
            .then(|| shown.URL().and_then(|u| u.path()))
            .flatten()
            .map(|p| PathBuf::from(p.to_string()))
            .filter(|p| !p.exists() || std::fs::remove_file(p).is_ok());
        if let Some(r) = reply.take() {
            r(path);
        }
    });
    panel.beginSheetModalForWindow_completionHandler(window, &handler);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_button_is_the_safe_one() {
        assert_eq!(CAPTURE_BUTTONS[0], "Don't allow");
        assert_eq!(DOWNLOAD_BUTTONS[0], "Cancel");
        assert_eq!(MORE_DOWNLOADS_BUTTONS[0], "Don't allow");
    }

    #[test]
    fn copy_is_sentence_case() {
        for s in CAPTURE_BUTTONS.iter().chain(&DOWNLOAD_BUTTONS).chain(&[REMEMBER]) {
            let rest: String = s.chars().skip(1).collect();
            assert_eq!(rest, rest.to_lowercase(), "{s}");
        }
    }
}
