//! Step 4: spaces, profiles, icons, favourites, pinned tabs, folders, private windows.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-4.md`.
//!
//! Stub: build this step here, inside `features/spaces/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct Spaces;

pub static FEATURE: Spaces = Spaces;

impl Feature for Spaces {
    fn install(&self, _cx: &AppContext) {}
}
