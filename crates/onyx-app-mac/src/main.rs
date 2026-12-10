//! Onyx for macOS.

mod context;
mod dates;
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

/// Whether two paths name one folder: symlinks and `..` resolved, and compared ignoring case
/// (the default APFS volume is case-insensitive; on a case-sensitive one this may refuse two
/// folders that differ only in case, which is the safe side for a guard). Shared by the
/// test-mode refusal and the bench's headless check.
pub(crate) fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    let resolve = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let fold = |p: PathBuf| p.to_string_lossy().to_lowercase();
    fold(resolve(a)) == fold(resolve(b))
}

/// Why `--self-test` or `--frame-test` may not run with this environment, if it may not: they
/// need `ONYX_DATA_DIR` set to a folder that isn't the user's own data.
fn test_mode_refusal(
    args: &[String],
    var: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Option<String> {
    let flag = ["--self-test", "--frame-test"]
        .into_iter()
        .find(|f| args.iter().any(|a| a == f))?;
    if var.as_ref().is_none_or(|v| v.is_empty()) {
        return Some(format!(
            "{flag} needs ONYX_DATA_DIR set, away from your own data"
        ));
    }
    let chosen = data_dir_from(var, home.clone());
    let own = data_dir_from(None, home);
    same_dir(&chosen, &own)
        .then(|| format!("{flag} needs ONYX_DATA_DIR to be a folder other than your own data"))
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

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    // SAFETY: a plain option setter, called before any other thread exists.
    // mi_option_purge_delay is option 15 in mimalloc 2.x: freed pages go back to the system at once.
    unsafe { libmimalloc_sys::mi_option_set(15, 0) };
    // First, before any lock, window or feature touches the data folder.
    let args: Vec<String> = std::env::args().collect();
    if let Some(why) =
        test_mode_refusal(&args, std::env::var_os(DATA_DIR_VAR), std::env::home_dir())
    {
        eprintln!("onyx: {why}");
        std::process::exit(2);
    }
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
    use super::{data_dir_from, same_dir, test_mode_refusal};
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

    #[test]
    fn test_modes_need_a_data_dir_of_their_own() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let home = Some(PathBuf::from("/Users/x"));
        let own = "/Users/x/Library/Application Support/Onyx";
        for flag in ["--self-test", "--frame-test"] {
            let a = args(&["onyx", flag, "out.json"]);
            assert!(test_mode_refusal(&a, None, home.clone()).is_some());
            assert!(test_mode_refusal(&a, Some("".into()), home.clone()).is_some());
            assert!(test_mode_refusal(&a, Some(own.into()), home.clone()).is_some());
            assert!(test_mode_refusal(&a, Some("/tmp/o".into()), home.clone()).is_none());
        }
        // Other launches are never refused.
        assert!(test_mode_refusal(&args(&["onyx"]), None, home).is_none());
    }

    #[test]
    fn same_dir_sees_through_case_dots_and_links() {
        let root = std::env::temp_dir().join(format!("onyx-same-dir-{}", std::process::id()));
        let real = root.join("Real");
        std::fs::create_dir_all(&real).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let other = root.join("Other");
        std::fs::create_dir_all(&other).unwrap();
        assert!(same_dir(&real, &link));
        assert!(same_dir(&real, &root.join("Other/../Real")));
        assert!(same_dir(&real, &root.join("REAL")));
        assert!(!same_dir(&real, &other));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
