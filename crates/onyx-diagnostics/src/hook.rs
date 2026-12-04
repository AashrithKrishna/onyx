//! The panic hook: write a scrubbed report, flush the tab store, then let the process abort.

use crate::report::{PanicReport, write_panic};
use crate::scrub::scrub;
use onyx_store::tabs::FlushHandle;
use std::backtrace::Backtrace;
use std::panic::{AssertUnwindSafe, PanicHookInfo, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Backtrace text is cut here so the hook never allocates without bound.
const MAX_BACKTRACE: usize = 64 * 1024;
const FLUSH_WAIT: Duration = Duration::from_millis(500);

type FlushFn = Arc<dyn Fn(Duration) -> bool + Send + Sync>;

/// Installs the hook. It builds a `PanicReport`, flushes `flush` (waiting at most 0.5 s for the
/// store's lock), writes the report, then calls the previous hook, so with `panic = "abort"` the
/// process still aborts.
pub fn install(dir: PathBuf, version: String, flush: FlushHandle) {
    install_with(dir, version, Arc::new(move |wait| flush.flush(wait)));
}

pub(crate) fn install_with(dir: PathBuf, version: String, flush: FlushFn) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        static IN_HOOK: AtomicBool = AtomicBool::new(false);
        if !IN_HOOK.swap(true, Ordering::SeqCst) {
            // Nothing here may panic: each step is guarded.
            let _ = catch_unwind(AssertUnwindSafe(|| handle(info, &dir, &version, &flush)));
            IN_HOOK.store(false, Ordering::SeqCst);
        }
        previous(info);
    }));
}

fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

fn handle(info: &PanicHookInfo<'_>, dir: &std::path::Path, version: &str, flush: &FlushFn) {
    let home = std::env::home_dir().unwrap_or_default();
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(non-text panic)".into());
    let report = PanicReport {
        when_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64),
        version: version.to_string(),
        os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        thread: std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string(),
        location: info
            .location()
            .map(|l| scrub(&l.to_string(), &home))
            .unwrap_or_default(),
        message: scrub(&cut(message, 4096), &home),
        backtrace: scrub(
            &cut(Backtrace::force_capture().to_string(), MAX_BACKTRACE),
            &home,
        ),
    };
    // Tabs first: a hung flush gives up after 0.5 s and the report is still written.
    let _ = catch_unwind(AssertUnwindSafe(|| flush(FLUSH_WAIT)));
    let _ = write_panic(dir, &report);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    const CHILD_DIR: &str = "ONYX_DIAG_CHILD_DIR";

    /// Runs only as the child of the tests below.
    #[test]
    fn child_panics() {
        let Some(dir) = std::env::var_os(CHILD_DIR).map(PathBuf::from) else {
            return;
        };
        let hang = std::env::var_os("ONYX_DIAG_CHILD_HANG").is_some();
        let marker = dir.join("flushed");
        install_with(
            dir.clone(),
            "1.0.0".into(),
            Arc::new(move |wait| {
                let _ = std::fs::write(&marker, "x");
                if hang {
                    std::thread::sleep(wait);
                    return false;
                }
                true
            }),
        );
        panic!("could not load https://private.example/secret?x=1");
    }

    fn run_child(dir: &std::path::Path, hang: bool) -> std::process::Output {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "hook::tests::child_panics", "--nocapture"])
            .env(CHILD_DIR, dir);
        if hang {
            cmd.env("ONYX_DIAG_CHILD_HANG", "1");
        }
        cmd.output().unwrap()
    }

    fn report_text(dir: &std::path::Path) -> String {
        let f = std::fs::read_dir(dir.join("Crashes"))
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with("panic-"))
            .expect("a panic file");
        std::fs::read_to_string(f.path()).unwrap()
    }

    #[test]
    fn hook_writes_report_flushes_and_chains() {
        let d = tempfile::tempdir().unwrap();
        let out = run_child(d.path(), false);
        assert!(
            !out.status.success(),
            "the child must still die from the panic"
        );
        assert!(d.path().join("flushed").is_file());
        let text = report_text(d.path());
        assert!(text.contains("message: could not load <url>"), "{text}");
        assert!(!text.contains("private.example"));
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("panicked"),
            "the previous hook ran"
        );
    }

    #[test]
    fn hook_survives_flush_that_hangs() {
        let d = tempfile::tempdir().unwrap();
        let out = run_child(d.path(), true);
        assert!(!out.status.success());
        assert!(report_text(d.path()).contains("message:"));
    }
}
