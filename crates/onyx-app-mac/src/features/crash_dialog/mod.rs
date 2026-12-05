//! A crash leaves a local report; the next launch says so once. Nothing is uploaded: the
//! dialog can reveal the log or copy a scrubbed summary, and that is all.
//!
//! The panic hook is installed when the window's features install (the store exists by then);
//! the dialog appears a moment after the first window is key, never for a report over 14 days
//! old, and never twice for one crash.

use std::cell::Cell;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSPasteboard,
    NSPasteboardTypeString, NSWorkspace,
};
use objc2_foundation::{NSArray, NSString, NSURL};
use onyx_diagnostics::report::{self, Pending};
use onyx_store::tabs::FlushHandle;

use crate::context::AppContext;
use crate::features::{Feature, WindowEvent};

pub struct CrashDialog;

pub static FEATURE: CrashDialog = CrashDialog;

pub const TITLE: &str = "Onyx quit unexpectedly last time";
pub const BODY: &str = "Your tabs were saved up to a moment before it quit. Onyx doesn't send anything anywhere. You can look at the report or copy a short summary if you want to share it.";
pub const REVEAL: &str = "Reveal crash log";
pub const COPY: &str = "Copy details";
pub const CLOSE: &str = "Close";
/// A report older than this is not worth a dialog.
const MAX_AGE_SECS: i64 = 14 * 24 * 3600;
/// After the first window is key, so the dialog never delays the first frame.
const SHOW_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Nothing,
    Show(Pending),
}

/// Show a crash only if there is one and it is recent.
pub fn decide(pending: Option<Pending>, now: i64) -> Decision {
    match pending {
        Some(p) if now - p.when_unix <= MAX_AGE_SECS => Decision::Show(p),
        _ => Decision::Nothing,
    }
}

/// What "Reveal crash log" selects: Onyx's own panic file, else macOS's `.ips`.
pub fn reveal_target(p: &Pending) -> Option<&Path> {
    p.panic.as_deref().or(p.ips.as_deref())
}

/// What "Copy details" copies: the scrubbed summary, never the raw report.
pub fn details(p: &Pending) -> &str {
    &p.summary
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Installs the panic hook that flushes the tabs and writes a report under `data_dir`.
pub fn install_hook(data_dir: &Path, flush: FlushHandle) {
    onyx_diagnostics::hook::install(
        data_dir.to_path_buf(),
        env!("CARGO_PKG_VERSION").to_string(),
        flush,
    );
}

/// Where macOS crash logs are looked for: the real home, but never when `ONYX_DATA_DIR` redirects
/// the data (a sandboxed run reads nothing outside its folder).
fn crash_home(data_dir: &Path) -> std::path::PathBuf {
    if crate::data_dir_overridden() {
        data_dir.to_path_buf()
    } else {
        std::env::home_dir().unwrap_or_else(|| data_dir.to_path_buf())
    }
}

/// Shows the dialog for the newest unseen crash, once. Choosing Reveal or Copy shows it again
/// until Close.
pub fn show_if_pending(mtm: MainThreadMarker, data_dir: &Path, home: &Path) {
    let Decision::Show(p) = decide(report::pending(data_dir, home, 0), now_unix()) else {
        return;
    };
    // Marked first: even a crash while the dialog is open does not bring it back.
    report::mark_seen(data_dir, p.when_unix);
    ask(mtm, std::rc::Rc::new(p));
}

/// One round of the dialog, as a sheet when a window exists; Reveal and Copy ask again.
fn ask(mtm: MainThreadMarker, p: std::rc::Rc<Pending>) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(TITLE));
    alert.setInformativeText(&NSString::from_str(BODY));
    for (title, label) in [
        (REVEAL, "Reveal the crash log in Finder"),
        (COPY, "Copy a short crash summary"),
        (CLOSE, "Close this message"),
    ] {
        let b = alert.addButtonWithTitle(&NSString::from_str(title));
        b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    }
    crate::features::window::sheet::alert(&alert, mtm, move |response| {
        if response == NSAlertFirstButtonReturn {
            if let Some(path) = reveal_target(&p) {
                reveal(path);
            }
        } else if response == NSAlertSecondButtonReturn {
            copy(details(&p));
        } else {
            return;
        }
        ask(mtm, p);
    });
}

fn reveal(path: &Path) {
    let url: Retained<NSURL> = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
}

fn copy(text: &str) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: NSPasteboardTypeString is an immutable extern static.
    pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
}

thread_local! {
    static HOOKED: Cell<bool> = const { Cell::new(false) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
}

impl Feature for CrashDialog {
    fn install(&self, cx: &AppContext) {
        if HOOKED.with(|h| h.replace(true)) {
            return;
        }
        if let Some(flush) = cx.controller.borrow().flush_handle() {
            install_hook(&cx.data_dir, flush);
        }
        // A real panic for hand-testing the report and dialog; debug builds only.
        if cfg!(debug_assertions) && std::env::args().any(|a| a == "--crash-test") {
            let when = DispatchTime::try_from(Duration::from_secs(4)).unwrap_or(DispatchTime::NOW);
            let _ = DispatchQueue::main().after(when, || panic!("--crash-test: deliberate panic"));
        }
    }

    fn on_window_event(&self, cx: &AppContext, event: WindowEvent) {
        if event != WindowEvent::BecameKey
            || !crate::features::settings_ui::is_main(cx)
            || SHOWN.with(|s| s.replace(true))
        {
            return;
        }
        let data_dir = cx.data_dir.clone();
        let when = DispatchTime::try_from(SHOW_DELAY).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
            show_if_pending(mtm, &data_dir, &crash_home(&data_dir));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_diagnostics::report::{PanicReport, mark_seen, pending, write_panic};

    fn report(when: i64, message: &str) -> PanicReport {
        PanicReport {
            when_unix: when,
            version: "1.0.0".into(),
            os: "macos aarch64".into(),
            thread: "main".into(),
            location: "src/a.rs:1".into(),
            message: message.into(),
            backtrace: String::new(),
        }
    }

    #[test]
    fn decide_shows_once_and_not_after_mark_seen() {
        let (dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write_panic(dir.path(), &report(1000, "boom")).unwrap();
        let first = pending(dir.path(), home.path(), 0);
        let Decision::Show(p) = decide(first, 1100) else {
            panic!("a fresh crash is shown");
        };
        mark_seen(dir.path(), p.when_unix);
        assert_eq!(decide(pending(dir.path(), home.path(), 0), 1100), Decision::Nothing);
    }

    #[test]
    fn decide_ignores_reports_over_14_days_old() {
        let (dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write_panic(dir.path(), &report(1000, "boom")).unwrap();
        let p = || pending(dir.path(), home.path(), 0);
        assert_eq!(decide(p(), 1000 + MAX_AGE_SECS + 1), Decision::Nothing);
        assert!(matches!(decide(p(), 1000 + MAX_AGE_SECS), Decision::Show(_)));
        assert_eq!(decide(None, 5), Decision::Nothing);
    }

    #[test]
    fn decide_prefers_panic_file_when_both_exist() {
        let p = Pending {
            panic: Some("/c/panic-1.txt".into()),
            ips: Some("/l/onyx-1.ips".into()),
            when_unix: 1,
            summary: String::new(),
        };
        assert_eq!(reveal_target(&p), Some(Path::new("/c/panic-1.txt")));
        let only_ips = Pending { panic: None, ..p };
        assert_eq!(reveal_target(&only_ips), Some(Path::new("/l/onyx-1.ips")));
    }

    #[test]
    fn copy_details_uses_scrubbed_summary_not_raw_report() {
        let (dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let msg = format!("could not open https://secret.example/x in {}/Library", home.path().display());
        write_panic(dir.path(), &report(1000, &msg)).unwrap();
        let p = pending(dir.path(), home.path(), 0).unwrap();
        let text = details(&p);
        assert!(!text.contains("secret.example") && !text.contains(&*home.path().to_string_lossy()));
        assert!(text.contains("<url>"));
    }

    #[test]
    fn dialog_copy_has_no_title_case_and_no_upload_promise_it_cannot_keep() {
        for label in [TITLE, REVEAL, COPY, CLOSE] {
            // Sentence case: every word after the first starts lowercase.
            for w in label.split_whitespace().skip(1) {
                assert!(w.chars().next().is_some_and(|c| !c.is_uppercase()), "{label}: {w}");
            }
        }
        assert!(BODY.contains("doesn't send anything anywhere"));
        for banned in ["upload", "report it to us", "we will"] {
            assert!(!BODY.to_lowercase().contains(banned));
        }
    }
}
