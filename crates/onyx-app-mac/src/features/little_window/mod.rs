//! Step 12: little window, links from other apps, window sync.
//! Plan: `docs/superpowers/plans/ (step 12 plan, not written yet)`.
//!
//! Stub: build this step here, inside `features/little_window/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct LittleWindow;

pub static FEATURE: LittleWindow = LittleWindow;

impl Feature for LittleWindow {
    fn install(&self, _cx: &AppContext) {}
}
