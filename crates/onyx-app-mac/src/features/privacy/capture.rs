//! Screenshots, Save as PDF and Print. Captures go through WebKit's own APIs for Onyx's own
//! web views only; nothing is written until the user picks a place in the save panel.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use block2::RcBlock;
use objc2_app_kit::{NSAlert, NSPasteboard, NSPasteboardTypePNG, NSSavePanel, NSWindow};
use objc2_foundation::{NSData, NSString, NSURL};
use onyx_engine::caps::PageCapture;
use onyx_privacy::titles::{Stamp, screenshot_name, tidy_title};
use url::Url;

use crate::features::window::Browser;

pub const SCREENSHOT_VISIBLE: &str = "privacy.screenshot_visible";
pub const SCREENSHOT_FULL: &str = "privacy.screenshot_full";
pub const SAVE_PDF: &str = "privacy.save_pdf";
pub const PRINT: &str = "privacy.print";
pub const SHARE: &str = "privacy.share";

pub const CAPTURE_FAILED: &str = "Couldn't capture this page.";
pub const SAVE_FAILED: &str = "Couldn't save the file.";
/// Full-page captures stop at this many pixels (longer pages are cut).
pub const MAX_FULL_HEIGHT: u32 = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    Visible,
    Full,
    SavePdf,
    Print,
    Share,
}

pub fn capture_for(action: &str) -> Option<Capture> {
    Some(match action {
        SCREENSHOT_VISIBLE => Capture::Visible,
        SCREENSHOT_FULL => Capture::Full,
        SAVE_PDF => Capture::SavePdf,
        PRINT => Capture::Print,
        SHARE => Capture::Share,
        _ => return None,
    })
}

/// (action, title, key, shift) for the File menu.
pub const MENU: [(&str, &str, &str, bool); 5] = [
    (SCREENSHOT_VISIBLE, "Capture visible area", "", false),
    (SCREENSHOT_FULL, "Capture full page", "", false),
    (SAVE_PDF, "Save as PDF…", "", false),
    (PRINT, "Print…", "p", false),
    (SHARE, "Share…", "", false),
];

/// The folder the save panel opens in. A normal window remembers the last one for the session;
/// a private window neither reads nor writes that memory.
#[derive(Debug, Default)]
pub struct Memory {
    last_dir: Option<PathBuf>,
}

impl Memory {
    pub fn dir_for(&self, private: bool, default: &Path) -> PathBuf {
        match (&self.last_dir, private) {
            (Some(d), false) => d.clone(),
            _ => default.to_owned(),
        }
    }

    pub fn remember(&mut self, private: bool, file: &Path) {
        if !private && let Some(dir) = file.parent() {
            self.last_dir = Some(dir.to_owned());
        }
    }
}

thread_local! {
    static MEMORY: RefCell<Memory> = RefCell::default();
}

pub(super) fn home_sub(name: &str) -> PathBuf {
    std::env::home_dir().map_or_else(|| PathBuf::from("/"), |h| h.join(name))
}

/// Local time now, for the screenshot name.
pub fn now_stamp() -> Stamp {
    // SAFETY: `time` and `localtime_r` write only into the locals passed to them.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        Stamp {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u8,
            day: tm.tm_mday as u8,
            hour: tm.tm_hour as u8,
            minute: tm.tm_min as u8,
            second: tm.tm_sec as u8,
        }
    }
}

/// The folder a save panel opens in: the last one used, else `default` under the home folder.
pub(super) fn dir_for(private: bool, default: &str) -> PathBuf {
    MEMORY.with(|m| m.borrow().dir_for(private, &home_sub(default)))
}

/// Remembers the folder of a file just saved (not for a private window).
pub(super) fn remember(private: bool, file: &Path) {
    MEMORY.with(|m| m.borrow_mut().remember(private, file));
}

/// A file name for a PDF of the page: its tidy title, or the host.
pub fn pdf_name(title: &str, host: &str) -> String {
    let t = tidy_title(title, host);
    let base: String = t.chars().map(|c| if matches!(c, '/' | ':' | '\\') { '-' } else { c }).collect();
    let base = base.trim().trim_start_matches('.');
    format!("{}.pdf", if base.is_empty() { host } else { base })
}

fn url_of(b: &Browser) -> Option<Url> {
    b.current.borrow().clone().filter(|u| matches!(u.scheme(), "http" | "https"))
}

pub fn run(b: &Rc<Browser>, which: Capture) {
    let Some(page) = b.shown_page() else { return };
    let private = b.cx.controller.borrow().is_private();
    let host = url_of(b).and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
    let id = b.id;
    let fail = move |text: &'static str| {
        if let Some(b) = crate::features::window::find(id) {
            b.toast(text);
        }
    };
    match which {
        Capture::Visible | Capture::Full => {
            let name = screenshot_name(&host, now_stamp());
            let done: Box<dyn FnOnce(Option<Vec<u8>>)> = Box::new(move |png| match png {
                Some(bytes) => choose(id, bytes, name, private),
                None => fail(CAPTURE_FAILED),
            });
            if which == Capture::Visible {
                page.snapshot_visible(None, done);
            } else {
                page.full_page_png(MAX_FULL_HEIGHT, done);
            }
        }
        Capture::SavePdf => {
            // SAFETY: property getter on the main thread.
            let title = unsafe { page.web_view().title() }.map(|t| t.to_string()).unwrap_or_default();
            let name = pdf_name(&title, &host);
            page.pdf(Box::new(move |pdf| match pdf {
                Some(bytes) => save(id, bytes, name, private, home_sub("Documents")),
                None => fail(CAPTURE_FAILED),
            }));
        }
        Capture::Print => {
            let Some(op) = page.print_operation() else { return fail(CAPTURE_FAILED) };
            op.setShowsPrintPanel(true);
            // SAFETY: runs the operation as a sheet on a live window; no delegate or selector,
            // and a null context, as the API allows.
            unsafe {
                op.runOperationModalForWindow_delegate_didRunSelector_contextInfo(&b.window, None, None, std::ptr::null_mut())
            };
        }
        Capture::Share => super::share::share(b),
    }
}

/// "Save…", "Copy to clipboard" or Cancel for a finished screenshot.
fn choose(window: u64, png: Vec<u8>, name: String, private: bool) {
    let Some(b) = crate::features::window::find(window) else { return };
    let alert = NSAlert::new(b.cx.mtm);
    alert.setMessageText(&NSString::from_str("Screenshot ready"));
    alert.setInformativeText(&NSString::from_str("Save it as a file or copy it to the clipboard."));
    for t in ["Save…", "Copy to clipboard", "Cancel"] {
        alert.addButtonWithTitle(&NSString::from_str(t));
    }
    let png = Cell::new(Some(png));
    let name = Cell::new(Some(name));
    let handler = RcBlock::new(move |response: isize| {
        let (Some(bytes), Some(name)) = (png.take(), name.take()) else { return };
        match response {
            1000 => save(window, bytes, name, private, home_sub("Pictures")),
            1001 => copy_png(&bytes),
            _ => {}
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&b.window, Some(&handler));
}

pub(super) fn copy_png(bytes: &[u8]) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: NSPasteboardTypePNG is an immutable extern static.
    pb.setData_forType(Some(&NSData::with_bytes(bytes)), unsafe { NSPasteboardTypePNG });
}

fn save(window: u64, bytes: Vec<u8>, name: String, private: bool, default_dir: PathBuf) {
    let Some(b) = crate::features::window::find(window) else { return };
    let panel = NSSavePanel::savePanel(b.cx.mtm);
    panel.setNameFieldStringValue(&NSString::from_str(&name));
    let dir = MEMORY.with(|m| m.borrow().dir_for(private, &default_dir));
    if let Some(s) = dir.to_str() {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(s))));
    }
    let bytes = Cell::new(Some(bytes));
    let shown = panel.clone();
    let handler = RcBlock::new(move |response: isize| {
        // NSModalResponseOK.
        let (1, Some(bytes), Some(url)) = (response, bytes.take(), shown.URL()) else { return };
        let Some(path) = url.path().map(|p| PathBuf::from(p.to_string())) else { return };
        match std::fs::write(&path, bytes) {
            Ok(()) => MEMORY.with(|m| m.borrow_mut().remember(private, &path)),
            Err(e) => {
                eprintln!("onyx: couldn't save {}: {e}", path.display());
                if let Some(b) = crate::features::window::find(window) {
                    b.toast(SAVE_FAILED);
                }
            }
        }
    });
    let window_ref: &NSWindow = &b.window;
    panel.beginSheetModalForWindow_completionHandler(window_ref, &handler);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_default_name_uses_host_and_time() {
        let s = Stamp { year: 2026, month: 12, day: 5, hour: 14, minute: 2, second: 9 };
        assert_eq!(screenshot_name("news.example.com", s), "Onyx news.example.com 2026-12-05 at 14.02.09.png");
        let now = now_stamp();
        assert!((2020..2100).contains(&now.year) && (1..=12).contains(&now.month) && now.hour < 24);
    }

    #[test]
    fn capture_failure_message() {
        assert_eq!(CAPTURE_FAILED, "Couldn't capture this page.");
    }

    #[test]
    fn print_and_pdf_action_strings_map_to_handlers() {
        assert_eq!(capture_for("privacy.print"), Some(Capture::Print));
        assert_eq!(capture_for("privacy.save_pdf"), Some(Capture::SavePdf));
        assert_eq!(capture_for("privacy.screenshot_visible"), Some(Capture::Visible));
        assert_eq!(capture_for("privacy.screenshot_full"), Some(Capture::Full));
        assert_eq!(capture_for("privacy.share"), Some(Capture::Share));
        assert_eq!(capture_for("privacy.nope"), None);
        for (action, ..) in MENU {
            assert!(capture_for(action).is_some());
        }
    }

    #[test]
    fn private_capture_remembers_nothing() {
        let default = PathBuf::from("/Users/x/Pictures");
        let mut m = Memory::default();
        m.remember(true, Path::new("/tmp/secret/a.png"));
        assert_eq!(m.dir_for(false, &default), default);
        m.remember(false, Path::new("/tmp/shots/a.png"));
        assert_eq!(m.dir_for(false, &default), PathBuf::from("/tmp/shots"));
        // A private window neither reads nor changes the remembered folder.
        assert_eq!(m.dir_for(true, &default), default);
        m.remember(true, Path::new("/tmp/other/a.png"));
        assert_eq!(m.dir_for(false, &default), PathBuf::from("/tmp/shots"));
    }

    #[test]
    fn pdf_name_is_safe() {
        assert_eq!(pdf_name("Issues - GitHub", "github.com"), "Issues.pdf");
        assert_eq!(pdf_name("a/b:c", "x.test"), "a-b-c.pdf");
        assert_eq!(pdf_name("", "x.test"), "x.test.pdf");
        assert_eq!(pdf_name("..hidden", "x.test"), "hidden.pdf");
    }
}
