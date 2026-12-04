//! Step 7: ad blocker wiring and the security surface.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-7.md`.

#![allow(dead_code, reason = "the views are wired up in the next commit")]

pub mod interstitial;
pub mod prompts;
pub mod site_settings;

use crate::context::AppContext;
use crate::features::Feature;

pub struct Security;

pub static FEATURE: Security = Security;

impl Feature for Security {
    fn install(&self, _cx: &AppContext) {}
}
