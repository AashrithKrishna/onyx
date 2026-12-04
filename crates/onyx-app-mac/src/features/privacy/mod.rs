//! Step 13a–c: privacy menu, boosts, media controls and downloads.
//! Plan: `docs/superpowers/plans/ (step 13 plan, not written yet)`.
//!
//! Stub: build this step here, inside `features/privacy/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct Privacy;

pub static FEATURE: Privacy = Privacy;

impl Feature for Privacy {
    fn install(&self, _cx: &AppContext) {}
}
