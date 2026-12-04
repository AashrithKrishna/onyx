//! Step 11: auto-import from any browser and the welcome tour.
//! Plan: `docs/superpowers/plans/ (step 11 plan, not written yet)`.
//!
//! Stub: build this step here, inside `features/import_tour/` only (see `features/mod.rs`).

use crate::context::AppContext;
use crate::features::Feature;

pub struct ImportTour;

pub static FEATURE: ImportTour = ImportTour;

impl Feature for ImportTour {
    fn install(&self, _cx: &AppContext) {}
}
