//! Step 5b: the stutter-free space swipe pager.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-5b.md`.
//!
//! Stub: build this step here, inside `features/pager/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct Pager;

pub static FEATURE: Pager = Pager;

impl Feature for Pager {
    fn install(&self, _cx: &AppContext) {}
}
