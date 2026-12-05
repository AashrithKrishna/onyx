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

/// Whether this is the hidden `--frame-test` run, which must never show a window to the user,
/// take focus or activate the app.
pub fn frame_test_mode() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|a| a == "--frame-test"))
}

/// Puts `window` on screen for the user, except in the frame test: there it goes behind every
/// other window at the desktop level, fully transparent and deaf to the mouse, and the app
/// stays unactivated, so nothing appears and nothing takes focus.
pub fn show_window(window: &objc2_app_kit::NSWindow) {
    if features::options::headless() {
        window.setLevel(-2_147_483_628 + 1);
        window.setAlphaValue(0.0);
        window.setIgnoresMouseEvents(true);
        window.orderBack(None);
        // Far outside every screen (AppKit keeps a normal window's title bar on a screen
        // unless it is told where to go after the fact).
        // A borderless window is not held on a screen.
        window.setStyleMask(objc2_app_kit::NSWindowStyleMask::Borderless);
        let frame = window.frame();
        window.setFrame_display(
            objc2_foundation::NSRect::new(
                objc2_foundation::NSPoint::new(-30000.0, frame.origin.y),
                frame.size,
            ),
            false,
        );
    } else {
        window.makeKeyAndOrderFront(None);
    }
}

/// Runs `f` on the main thread in `ms` milliseconds, in a run-loop turn of its own (work
/// queued with `exec_async` runs in the same turn as the code that queued it).
pub fn later(ms: u64, f: impl FnOnce() + Send + 'static) {
    let when = dispatch2::DispatchTime::try_from(std::time::Duration::from_millis(ms))
        .unwrap_or(dispatch2::DispatchTime::NOW);
    let _ = dispatch2::DispatchQueue::main().after(when, f);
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

pub fn probe_ms() -> f64 {
    static T: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    T.get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
        * 1000.0
}
pub struct SlowGuard(&'static str, std::time::Instant);
impl SlowGuard {
    pub fn new(n: &'static str) -> Self {
        SlowGuard(n, std::time::Instant::now())
    }
}
impl Drop for SlowGuard {
    fn drop(&mut self) {
        let ms = self.1.elapsed().as_secs_f64() * 1000.0;
        if ms > 2.0 {
            eprintln!("SLOW {:.0} {} {ms:.1}ms", probe_ms(), self.0);
        }
    }
}

pub fn install_busy_probe() {
    use std::cell::Cell;
    use std::ffi::c_void;
    thread_local! { static T: Cell<f64> = const { Cell::new(0.0) }; }
    unsafe extern "C" {
        fn CFRunLoopObserverCreateWithHandler(
            a: *const c_void,
            act: u64,
            rep: u8,
            order: i64,
            b: *const c_void,
        ) -> *mut c_void;
        fn CFRunLoopGetMain() -> *mut c_void;
        fn CFRunLoopAddObserver(rl: *mut c_void, o: *mut c_void, m: *const c_void);
        static kCFRunLoopCommonModes: *const c_void;
    }
    let wake = block2::RcBlock::new(|_o: *mut c_void, _a: u64| T.with(|t| t.set(probe_ms())));
    let sleep = block2::RcBlock::new(|_o: *mut c_void, _a: u64| {
        let w = T.with(|t| t.get());
        let now = probe_ms();
        if now - w > 10.0 {
            eprintln!("BUSY {:.0} {:.1}ms", now, now - w);
        }
    });
    unsafe {
        for (blk, act, order) in [(&wake, 64u64, 0i64), (&sleep, 32, i64::MAX / 2)] {
            let o = CFRunLoopObserverCreateWithHandler(
                std::ptr::null(),
                act,
                1,
                order,
                (&**blk) as *const _ as *const c_void,
            );
            CFRunLoopAddObserver(CFRunLoopGetMain(), o, kCFRunLoopCommonModes);
        }
    }
    std::mem::forget(wake);
    std::mem::forget(sleep);
}
