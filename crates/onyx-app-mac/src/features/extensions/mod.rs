//! Step 8: extensions (Bitwarden in every space).
//! Plan: `docs/superpowers/plans/ (step 8 plan, not written yet)`.
//!
//! Stub: build this step here, inside `features/extensions/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct Extensions;

pub static FEATURE: Extensions = Extensions;

impl Feature for Extensions {
    fn install(&self, _cx: &AppContext) {}
}
