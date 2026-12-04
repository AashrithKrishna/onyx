//! Onyx for macOS.

mod app;
mod favicons;
mod pages;
mod preview;
mod sidebar;
mod single_instance;
mod window;

use std::path::PathBuf;

use objc2::MainThreadMarker;
use single_instance::Acquire;

fn data_dir() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Library/Application Support/Onyx")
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
