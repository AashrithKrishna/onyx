//! Memory of a process, as Activity Monitor's "Memory" column shows it.

/// `ri_phys_footprint` from `proc_pid_rusage(RUSAGE_INFO_V4)` in bytes, or `None` if the
/// process is gone or not ours to inspect.
pub fn footprint(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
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

#[cfg(test)]
mod tests {
    #[test]
    fn footprint_of_self_is_nonzero() {
        let me = std::process::id() as i32;
        assert!(super::footprint(me).is_some_and(|b| b > 0));
        assert_eq!(super::footprint(0), None);
    }
}
