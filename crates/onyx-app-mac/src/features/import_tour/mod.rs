//! Step 11: importing from other browsers and the welcome tour.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-11.md`. The pure parts live in
//! `onyx-onboarding`; the page in `resources/welcome`, shown by `onyx-engine-webkit`'s `LocalPage`.

pub mod import;

use std::rc::Rc;

use objc2_app_kit::NSEventModifierFlags;

use crate::context::AppContext;
use crate::features::{Feature, MenuItem};

const IMPORT_SHEET: &str = "import.sheet";

pub struct ImportTour;

pub static FEATURE: ImportTour = ImportTour;

/// The normal window's context: imports and the tour never run in a private window.
fn normal_cx() -> Option<Rc<AppContext>> {
    crate::features::window::normal().map(|b| b.cx.clone())
}

impl Feature for ImportTour {
    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "File",
            title: "Import from another browser…".into(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action: IMPORT_SHEET,
        }]
    }

    fn on_action(&self, _cx: &AppContext, action: &str) -> bool {
        match action {
            IMPORT_SHEET => {
                if let Some(cx) = normal_cx() {
                    import::sheet::show_sheet(&cx);
                }
                true
            }
            _ => false,
        }
    }
}

/// Writes the settings file: the saved values, minus `cleared`, with every value set now on
/// top (unregistered keys in the file are kept).
pub(crate) fn save_settings(cx: &AppContext, cleared: &[&str]) {
    let path = onyx_store::settings_file(&cx.data_dir);
    let mut saved: serde_json::Map<String, serde_json::Value> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    for k in cleared {
        saved.remove(*k);
    }
    if let serde_json::Value::Object(now) = cx.settings.borrow().to_json() {
        saved.extend(now);
    }
    let bytes = serde_json::to_vec_pretty(&saved).unwrap_or_default();
    if let Err(e) = onyx_store::atomic::write(&path, &bytes) {
        eprintln!("onyx: couldn't save settings: {e}");
    }
}
