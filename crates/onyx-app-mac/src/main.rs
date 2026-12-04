//! Onyx for macOS.

mod context;
mod features;

use std::path::PathBuf;

use features::shell::single_instance::{self, Acquire};
use features::shell::{self as app};
use objc2::MainThreadMarker;

/// Set to keep every piece of Onyx data (tabs, snapshots, favicons, settings, the instance
/// lock and socket) in another folder: for tests and the bench, never the user's own data.
const DATA_DIR_VAR: &str = "ONYX_DATA_DIR";

/// `ONYX_DATA_DIR` if set (and not empty), else `~/Library/Application Support/Onyx`.
fn data_dir() -> PathBuf {
    data_dir_from(std::env::var_os(DATA_DIR_VAR), std::env::home_dir())
}

/// True when `ONYX_DATA_DIR` redirects the data: such a sandbox never imports Nook's tabs.
fn data_dir_overridden() -> bool {
    std::env::var_os(DATA_DIR_VAR).is_some_and(|v| !v.is_empty())
}

fn data_dir_from(var: Option<std::ffi::OsString>, home: Option<PathBuf>) -> PathBuf {
    match var.filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => home
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("Library/Application Support/Onyx"),
    }
}

/// Milliseconds since this process started (exec), from the kernel.
fn ms_since_exec() -> Option<u128> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: `info` is writable for `size` bytes; the kernel fills it for our own PID.
    let n = unsafe {
        libc::proc_pidinfo(
            std::process::id() as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: zero-initialised POD, filled by the kernel.
    let info = unsafe { info.assume_init() };
    let start = std::time::UNIX_EPOCH
        + std::time::Duration::from_secs(info.pbi_start_tvsec)
        + std::time::Duration::from_micros(info.pbi_start_tvusec);
    start.elapsed().ok().map(|d| d.as_millis())
}

/// With `ONYX_REPORT_LAUNCH` set (the bench sets it), prints when the first frame is committed.
pub fn report_first_frame() {
    if std::env::var_os("ONYX_REPORT_LAUNCH").is_some()
        && let Some(ms) = ms_since_exec()
    {
        eprintln!("onyx: first frame {ms} ms after launch");
    }
}

fn main() {
    // Hidden helper mode: the rule-list compile runs here and exits, before any AppKit.
    if onyx_security::blocking::run_helper_if_requested() {
        return;
    }
    // `--delivery-probe` (the release gate's Keychain check) runs without a window and exits.
    if features::updates::probe::run_if_requested() {
        return;
    }
    let mtm = MainThreadMarker::new().expect("Onyx must start on the main thread");
    let mode = match single_instance::acquire(&data_dir()) {
        Ok(Acquire::Primary(listener)) => app::Mode::Primary(Some(listener)),
        Ok(Acquire::Secondary(forwarder)) => app::Mode::Secondary(forwarder),
        Err(e) => {
            // Still usable, just without forwarding from later launches.
            eprintln!("onyx: single-instance lock unavailable: {e}");
            app::Mode::Primary(None)
        }
    };
    app::run(mtm, mode);
}

#[cfg(test)]
mod tests {
    use super::data_dir_from;
    use std::path::PathBuf;

    #[test]
    fn data_dir_follows_the_override() {
        let home = Some(PathBuf::from("/Users/x"));
        assert_eq!(
            data_dir_from(None, home.clone()),
            PathBuf::from("/Users/x/Library/Application Support/Onyx")
        );
        assert_eq!(
            data_dir_from(Some("".into()), home.clone()),
            PathBuf::from("/Users/x/Library/Application Support/Onyx")
        );
        assert_eq!(
            data_dir_from(Some("/tmp/o".into()), home),
            PathBuf::from("/tmp/o")
        );
    }
}
