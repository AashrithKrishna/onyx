//! Step 6: command bar, Option+digit, Ctrl+Tab.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-6.md`.
//!
//! Stub: build this step here, inside `features/command_bar/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct CommandBar;

pub static FEATURE: CommandBar = CommandBar;

impl Feature for CommandBar {
    fn install(&self, _cx: &AppContext) {}
}
