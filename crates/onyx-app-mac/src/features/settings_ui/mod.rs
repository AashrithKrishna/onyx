//! Step 10: the Settings window. Plan: `docs/superpowers/plans/2026-12-05-onyx-step-10.md`.

use std::path::PathBuf;

use onyx_settings::Registry as Settings;

use crate::context::AppContext;
use crate::features::{FEATURES, Feature};

pub struct SettingsUi;

pub static FEATURE: SettingsUi = SettingsUi;

/// A resource: `Contents/Resources/<bundled>` inside Onyx.app, else the source tree's
/// `crates/onyx-app-mac/resources/<source>` (a `cargo run` build).
pub fn resource(bundled: &str, source: &str) -> PathBuf {
    let in_bundle = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("Resources")))
        .filter(|r| r.is_dir());
    match in_bundle {
        Some(r) => r.join(bundled),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(source),
    }
}

/// Sends `action` to every feature (a notification, unlike `dispatch_action`, which stops at
/// the first feature that handles it).
pub fn broadcast(cx: &AppContext, action: &str) {
    for f in FEATURES {
        f.on_action(cx, action);
    }
}

impl Feature for SettingsUi {
    fn register_settings(&self, settings: &mut Settings) {
        onyx_settings::unowned::register_unowned(settings);
    }
}
