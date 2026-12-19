//! Step 10: the Settings window. Plan: `docs/superpowers/plans/2026-12-05-onyx-step-10.md`.

pub mod downloads_ext;
pub mod engines;
pub mod index;
pub mod model;
pub mod pages;
pub mod present;
pub mod shortcuts;
pub mod style;
pub mod websites;
pub mod window;

use std::path::PathBuf;

use objc2_app_kit::NSEventModifierFlags;
use onyx_settings::Registry as Settings;

pub use model::contribute;

use crate::context::AppContext;
use crate::features::{FEATURES, Feature, MenuItem};

pub struct SettingsUi;

pub static FEATURE: SettingsUi = SettingsUi;

const OPEN: &str = "settings.open";

/// A resource: `Contents/Resources/<bundled>` inside Onyx.app, else the source tree's
/// `crates/onyx-app-mac/resources/<source>` (a `cargo run` build).
pub fn resource(bundled: &str, source: &str) -> PathBuf {
    let in_bundle = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("Resources")))
        .filter(|r| r.is_dir());
    match in_bundle {
        Some(r) => r.join(bundled),
        // Release binaries carry no build-machine path, so the fallback is relative there.
        None => PathBuf::from(if cfg!(debug_assertions) {
            env!("CARGO_MANIFEST_DIR")
        } else {
            "crates/onyx-app-mac"
        })
        .join("resources")
            .join(source),
    }
}

/// Whether `cx` is the normal window's context, the one Settings edits. `install` runs once
/// per window; page bodies are contributed only for this one.
pub fn is_main(cx: &AppContext) -> bool {
    crate::context::context().is_some_and(|c| std::ptr::eq(&*c, cx))
}

/// Sends `action` to every feature (a notification, unlike `dispatch_action`, which stops at
/// the first feature that handles it).
pub fn broadcast(cx: &AppContext, action: &str) {
    for f in FEATURES {
        f.on_action(cx, action);
    }
}

/// Writes `key` from code outside the window (a page body), saves and tells every feature.
pub fn set(cx: &AppContext, key: &str, v: serde_json::Value) -> bool {
    let ok = cx.settings.borrow_mut().set_json(key, v).is_ok();
    if ok {
        window::changed(cx, key);
    }
    ok
}

/// Flips a switch setting on the main window's settings (the ones Settings edits), saves and
/// tells every feature. `None` when `key` is not a registered bool.
pub fn toggle(key: &str) -> Option<bool> {
    let cx = crate::context::context()?;
    if !cx.settings.borrow_mut().toggle_bool(key) {
        return None;
    }
    let now = cx.settings.borrow().value_json(key).and_then(|v| v.as_bool());
    commit(&cx, &[key], &[]);
    now
}

/// The settings file now: saved keys this build does not register are kept, `cx`'s values
/// win, a registered key that is back at its default is dropped, and so is each of `cleared`.
pub fn write_file(cx: &AppContext, cleared: &[&str]) {
    let path = onyx_store::settings_file(&cx.data_dir);
    let saved: serde_json::Value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let on_disk = saved.clone();
    let mut json = model::merged_for_save(saved, &cx.settings.borrow());
    // A private window's allowed sites last for its session; whatever it saves, they do not reach the file.
    if cx.controller.borrow().is_private() {
        model::keep_saved(&mut json, &on_disk, &model::PRIVATE_SESSION_ONLY);
    }
    if let Some(o) = json.as_object_mut() {
        for k in cleared {
            o.remove(*k);
        }
    }
    let bytes = serde_json::to_vec_pretty(&json).unwrap_or_default();
    if let Err(e) = onyx_store::atomic::write(&path, &bytes) {
        eprintln!("onyx: couldn't save settings: {e}");
    }
}

/// Every write of a setting outside the Settings window ends here: saves the file and sends
/// `settings.changed:<key>` for each key, so the app applies it and an open Settings window
/// shows it. Never write the settings file from anywhere else.
pub fn commit(cx: &AppContext, keys: &[&str], cleared: &[&str]) {
    write_file(cx, cleared);
    for key in keys {
        window::announce(cx, key);
    }
}

impl Feature for SettingsUi {
    fn register_settings(&self, settings: &mut Settings) {
        onyx_settings::unowned::register_unowned(settings);
    }

    fn install(&self, cx: &AppContext) {
        if is_main(cx) {
            pages::contribute_all();
            index::register_all();
            pages::apply_appearance(cx);
            // The main menu is set right after the window opens.
            dispatch2::DispatchQueue::main().exec_async(|| {
                if let Some(cx) = crate::context::context() {
                    shortcuts::after_menu(&cx);
                }
            });
        }
        // Debug builds: `ONYX_DEBUG_SETTINGS=<key>` opens Settings on that key after launch
        // (`settings.open` for the first tab), for checking the window without input.
        #[cfg(debug_assertions)]
        if let Ok(what) = std::env::var("ONYX_DEBUG_SETTINGS") {
            let _ = dispatch2::DispatchQueue::main().after(
                dispatch2::DispatchTime::try_from(std::time::Duration::from_secs(2))
                    .expect("a short delay"),
                move || {
                    if let Some(cx) = crate::context::context() {
                        let action = if what.contains('.') && what != OPEN {
                            format!("settings.open:{what}")
                        } else {
                            OPEN.to_string()
                        };
                        crate::features::dispatch_action(&cx, &action);
                    }
                },
            );
        }
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "Onyx",
            title: "Settings…".into(),
            key: ",".into(),
            modifiers: NSEventModifierFlags::Command,
            action: OPEN,
        }]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action == OPEN {
            window::open(cx);
            return true;
        }
        if let Some(key) = model::deep_link(action) {
            window::open_at(key);
            return true;
        }
        if action == "settings.changed:ui.appearance" {
            pages::apply_appearance(cx);
        }
        if action.starts_with("settings.changed:") || action == "fonts.changed" {
            window::refresh();
        }
        false
    }

    fn on_event(&self, cx: &AppContext, event: &objc2_app_kit::NSEvent) -> bool {
        shortcuts::on_event(cx, event)
    }

    fn on_quit(&self, _cx: &AppContext) {
        window::save_now();
    }
}

