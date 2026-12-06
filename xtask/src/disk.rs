//! Free-disk guard for the long tasks (`selftest`, `frames`, `bench`): they refuse to start below
//! 10 GB free and stop cleanly if free space falls under 5 GB while they run (a build, a test
//! app's caches and recordings can fill a nearly full disk and leave the Mac unable to save).

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

/// Below this a task will not start.
pub const START_MIN: u64 = 10_000_000_000;
/// Below this a running task stops.
pub const STOP_MIN: u64 = 5_000_000_000;
/// How often a running task looks.
const EVERY: Duration = Duration::from_secs(2);

/// Bytes free (to an ordinary user) on the volume holding `path`.
pub fn free_bytes(path: &Path) -> Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).context("path with a NUL")?;
    // SAFETY: `statvfs` fills the zeroed struct for a valid NUL-terminated path.
    let st = unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("reading free space on {}", path.display()));
        }
        st
    };
    Ok(u64::from(st.f_bavail) * st.f_frsize)
}

/// The least free space across the repository's volume and the temporary folder's.
fn least_free() -> Result<u64> {
    Ok(free_bytes(&crate::bundle::root())?.min(free_bytes(&std::env::temp_dir())?))
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

fn ensure_start(free: u64) -> Result<()> {
    if free < START_MIN {
        bail!(
            "only {} free; need {} to start (free some space, then try again)",
            gb(free),
            gb(START_MIN)
        );
    }
    Ok(())
}

fn ensure_running(free: u64) -> Result<()> {
    if free < STOP_MIN {
        bail!(
            "free space fell to {}, under {}: stopped",
            gb(free),
            gb(STOP_MIN)
        );
    }
    Ok(())
}

/// Refuses to start a task below 10 GB free.
pub fn check_start() -> Result<()> {
    ensure_start(least_free()?)
}

/// Looked at from a task's wait loop: errors once free space is under 5 GB (at most every
/// 2 seconds does it read the disk).
pub struct Watch(Instant);

impl Watch {
    pub fn new() -> Watch {
        Watch(Instant::now())
    }

    pub fn poll(&mut self) -> Result<()> {
        if self.0.elapsed() < EVERY {
            return Ok(());
        }
        self.0 = Instant::now();
        ensure_running(least_free()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_needs_ten_gb_and_running_needs_five() {
        assert!(ensure_start(START_MIN).is_ok());
        let e = ensure_start(START_MIN - 1).unwrap_err().to_string();
        assert!(e.contains("need 10.0 GB"), "{e}");
        assert!(ensure_running(STOP_MIN).is_ok());
        let e = ensure_running(STOP_MIN - 1).unwrap_err().to_string();
        assert!(e.contains("under 5.0 GB"), "{e}");
        // Between the two a running task carries on (it would not have started).
        assert!(ensure_running(7_000_000_000).is_ok() && ensure_start(7_000_000_000).is_err());
    }

    #[test]
    fn free_space_of_a_real_folder_reads() {
        let free = free_bytes(&std::env::temp_dir()).unwrap();
        assert!(free > 0);
        assert!(free_bytes(Path::new("/definitely/not/here")).is_err());
    }
}
