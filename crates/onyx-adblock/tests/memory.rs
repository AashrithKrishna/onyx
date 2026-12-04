//! Measures the live heap held by the cosmetic engine built from the bundled lists.
//! Prints the numbers; asserts only a generous ceiling so a regression is noticed.

use onyx_adblock::{CosmeticEngine, bundled_lists};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;

struct Counting;

static LIVE: AtomicIsize = AtomicIsize::new(0);

// SAFETY: forwards every call to the system allocator unchanged and only counts sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        // SAFETY: same layout contract as the caller's.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        // SAFETY: `ptr` came from `alloc` above with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(
            new_size as isize - layout.size() as isize,
            Ordering::Relaxed,
        );
        // SAFETY: same contract as GlobalAlloc::realloc.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

#[test]
fn cosmetic_engine_memory() {
    let lists = bundled_lists();

    let before = live();
    let start = Instant::now();
    let engine = CosmeticEngine::from_lists(&lists);
    let build_time = start.elapsed();
    let built = live() - before;

    let bytes = engine.serialize();
    let rules = engine.rule_count();
    drop(engine);

    let before = live();
    let start = Instant::now();
    let loaded = CosmeticEngine::deserialize(&bytes).expect("round trip");
    let load_time = start.elapsed();
    // Warm one lookup so lazily built state is counted.
    let _ = loaded.selectors_for("https://www.google.com/");
    let deserialized = live() - before;

    eprintln!(
        "cosmetic engine: {rules} rules; built {:.2} MB in {build_time:?}; \
         serialized {:.2} MB; deserialized {:.2} MB in {load_time:?}",
        built as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        deserialized as f64 / 1e6,
    );
    assert!(rules > 500, "only {rules} rules kept");
    assert!(
        deserialized < 64_000_000,
        "cosmetic engine holds {deserialized} bytes"
    );
    drop(loaded);
}
