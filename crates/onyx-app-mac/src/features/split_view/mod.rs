//! Step 9: split view, peek and compact mode.
//! Plan: `docs/superpowers/plans/ (step 9 plan, not written yet)`.
//!
//! Stub: build this step here, inside `features/split_view/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct SplitView;

pub static FEATURE: SplitView = SplitView;

impl Feature for SplitView {
    fn install(&self, _cx: &AppContext) {}
}
