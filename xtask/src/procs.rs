//! Process memory inspection (macOS): footprint and the app's process family.

use std::ffi::c_int;

// Private libsystem call (bench-only): the PID that "owns" a helper process.
unsafe extern "C" {
    fn responsibility_get_pid_responsible_for_pid(pid: libc::pid_t) -> libc::pid_t;
}

#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: i32,
    pub name: String,
    pub footprint: u64,
}

/// `ri_phys_footprint` from `proc_pid_rusage(RUSAGE_INFO_V4)`, or `None` if the pid is gone or not ours.
pub fn footprint(pid: i32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: `info` is a valid, writable rusage_info_v4; the kernel fills it when the call returns 0.
    let rc = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V4,
            info.as_mut_ptr() as *mut libc::rusage_info_t,
        )
    };
    // SAFETY: zero-initialised POD struct, valid whether or not the call filled it.
    (rc == 0).then(|| unsafe { info.assume_init() }.ri_phys_footprint)
}

fn name_of(pid: i32) -> String {
    let mut buf = [0u8; 256];
    // SAFETY: buf is writable for its full length, which we pass as the size.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    String::from_utf8_lossy(&buf[..n.max(0) as usize]).into_owned()
}

fn all_pids() -> Vec<i32> {
    // SAFETY: a null buffer with size 0 asks for the byte count needed.
    let bytes = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if bytes <= 0 {
        return vec![];
    }
    // Headroom: processes can spawn between the two calls.
    let mut pids = vec![0 as c_int; bytes as usize / size_of::<c_int>() + 64];
    // SAFETY: the buffer is writable for the byte size we pass.
    let got = unsafe {
        libc::proc_listallpids(
            pids.as_mut_ptr().cast(),
            (pids.len() * size_of::<c_int>()) as c_int,
        )
    };
    pids.truncate(got.max(0) as usize / size_of::<c_int>());
    pids.retain(|&p| p > 0);
    pids
}

/// The app plus every process it is responsible for (WebContent, Networking, GPU, ...).
/// Empty if `app_pid` isn't a live process.
pub fn family(app_pid: i32) -> Vec<Proc> {
    if footprint(app_pid).is_none() {
        return vec![];
    }
    all_pids()
        .into_iter()
        .filter(|&p| {
            // SAFETY: plain pid_t in, pid_t out; no pointers.
            p == app_pid || unsafe { responsibility_get_pid_responsible_for_pid(p) } == app_pid
        })
        .filter_map(|pid| {
            Some(Proc {
                pid,
                name: name_of(pid),
                footprint: footprint(pid)?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footprint_of_self_is_positive() {
        assert!(footprint(std::process::id() as i32).unwrap() > 1_000_000);
    }

    #[test]
    fn family_of_missing_pid_is_empty() {
        assert!(family(999_999).is_empty());
    }

    #[test]
    fn family_of_self_contains_self() {
        let me = std::process::id() as i32;
        assert!(family(me).iter().any(|p| p.pid == me));
    }
}
