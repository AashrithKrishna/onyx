//! Step 13d: the AI chat panel on the right of the page. Read-only: it sees only what the
//! person sends (a question, or the shown page's text), and has no tools that act.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-ai-live-app.md`.

pub mod keychain;
pub(crate) mod model;
mod panel;

use std::sync::OnceLock;

use objc2_app_kit::NSEventModifierFlags;
use onyx_ai::ProviderKind;
use onyx_settings::{Key, Registry as Settings};

use crate::context::AppContext;
use crate::features::{Feature, MenuItem};

pub struct Ai;

pub static FEATURE: Ai = Ai;

const TOGGLE: &str = "ai.toggle";

struct Keys {
    provider: Key<ProviderKind>,
    model: Key<String>,
    base_url: Key<String>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

impl Feature for Ai {
    fn register_settings(&self, settings: &mut Settings) {
        let d = model::Prefs::default();
        let _ = KEYS.set(Keys {
            provider: settings.register(
                "ai.provider",
                d.kind,
                "Assistant provider",
                &["ai", "assistant", "chat", "provider", "claude", "gemini"],
            ),
            model: settings.register(
                "ai.model",
                d.model,
                "Assistant model",
                &["ai", "assistant", "chat", "model", "claude", "opus"],
            ),
            base_url: settings.register(
                "ai.base_url",
                d.base_url,
                "Assistant base URL",
                &["ai", "assistant", "url", "endpoint", "ollama"],
            ),
        });
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "View",
            title: "Show or hide assistant".into(),
            key: "a".into(),
            modifiers: NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
            action: TOGGLE,
        }]
    }

    fn on_action(&self, _cx: &AppContext, action: &str) -> bool {
        if action != TOGGLE {
            return false;
        }
        panel::toggle();
        true
    }
}

pub(crate) fn prefs(cx: &AppContext) -> model::Prefs {
    let (Some(k), s) = (KEYS.get(), cx.settings.borrow()) else {
        return model::Prefs::default();
    };
    model::Prefs {
        kind: s.get(&k.provider),
        model: s.get(&k.model),
        base_url: s.get(&k.base_url),
    }
}

/// Stores the prefs in the settings file, keeping keys other windows or features wrote.
pub(crate) fn save_prefs(cx: &AppContext, p: &model::Prefs) {
    let Some(k) = KEYS.get() else { return };
    {
        let mut s = cx.settings.borrow_mut();
        s.set(&k.provider, p.kind);
        s.set(&k.model, p.model.clone());
        s.set(&k.base_url, p.base_url.clone());
    }
    let path = onyx_store::settings_file(&cx.data_dir);
    let mut saved: serde_json::Value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if let (Some(obj), serde_json::Value::Object(new)) =
        (saved.as_object_mut(), cx.settings.borrow().to_json())
    {
        obj.extend(new);
    }
    let bytes = serde_json::to_vec_pretty(&saved).unwrap_or_default();
    if let Err(e) = onyx_store::atomic::write(&path, &bytes) {
        eprintln!("onyx: couldn't save settings: {e}");
    }
}
