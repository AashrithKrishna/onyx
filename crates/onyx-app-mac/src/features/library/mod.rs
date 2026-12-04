//! Step 5c: the swipe-left Library.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-5c.md`.
//!
//! Stub: build this step here, inside `features/library/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct Library;

pub static FEATURE: Library = Library;

impl Feature for Library {
    fn install(&self, _cx: &AppContext) {}
}
