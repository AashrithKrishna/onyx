//! Step 5a: space themes in Zen's model.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-5a.md`.
//!
//! Stub: build this step here, inside `features/themes/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct Themes;

pub static FEATURE: Themes = Themes;

impl Feature for Themes {
    fn install(&self, _cx: &AppContext) {}
}
