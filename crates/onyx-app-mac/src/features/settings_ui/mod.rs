//! Step 10: settings window, fonts, theme files and app icons.
//! Plan: `docs/superpowers/plans/ (step 10 plan, not written yet)`.
//!
//! Stub: build this step here, inside `features/settings_ui/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct SettingsUi;

pub static FEATURE: SettingsUi = SettingsUi;

impl Feature for SettingsUi {
    fn install(&self, _cx: &AppContext) {}
}
