//! Giving memory back when Onyx goes to the background.

use std::sync::atomic::{AtomicU64, Ordering};

unsafe extern "C" {
    /// libmalloc: returns free pages of every zone to the system. Returns the bytes freed.
    fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
}

static PURGES: AtomicU64 = AtomicU64::new(0);
static RELIEFS: AtomicU64 = AtomicU64::new(0);

/// Onyx stopped being the active app: every feature drops what it can rebuild (the same hook
/// the system's memory-pressure warning uses), then malloc hands back its free pages from a
/// worker, so the main thread never waits for it.
pub fn purge() {
    PURGES.fetch_add(1, Ordering::SeqCst);
    for b in crate::features::window::windows() {
        for f in crate::features::FEATURES {
            f.on_memory_pressure(&b.cx);
        }
    }
    std::thread::spawn(|| {
        // SAFETY: mimalloc's collect (the Rust heap), safe from any thread.
        unsafe { libmimalloc_sys::mi_collect(true) };
        // SAFETY: a null zone means all zones; goal 0 frees everything that is free.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
        RELIEFS.fetch_add(1, Ordering::SeqCst);
    });
}

/// (purges asked for, malloc reliefs finished), for the self-test.
pub fn counts() -> (u64, u64) {
    (
        PURGES.load(Ordering::SeqCst),
        RELIEFS.load(Ordering::SeqCst),
    )
}
