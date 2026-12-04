//! Step 7: ad blocker wiring and the security surface.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-7.md`.
//!
//! Stub: build this step here, inside `features/security/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct Security;

pub static FEATURE: Security = Security;

impl Feature for Security {
    fn install(&self, _cx: &AppContext) {}
}
