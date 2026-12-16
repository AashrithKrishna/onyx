//! The assistant: a column beside the page that organizes the space's tabs and finds what the
//! person read, with Apple Intelligence on this Mac (`apple.rs`) or, without it, by site and by
//! search. It has no tools that act; an Organize tabs plan changes nothing until Apply.
//!
//! The `ai.*` provider settings and the Keychain keys belong to Translate and Look it up
//! (`provider.rs`); their card lives in the panel.
//! Plans: `docs/superpowers/plans/2026-12-05-onyx-ai-live-app.md`,
//! `docs/superpowers/plans/2026-12-06-onyx-ai-library-organize.md`.

mod apple;
pub mod keychain;
pub(crate) mod model;
mod panel;
pub(crate) mod provider;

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
    about_user: Key<String>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

impl Feature for Ai {
    fn register_settings(&self, settings: &mut Settings) {
        let d = provider::Prefs::default();
        let _ = KEYS.set(Keys {
            provider: settings.register(
                "ai.provider",
                d.kind,
                "Provider for Translate and Look it up",
                &["ai", "assistant", "chat", "provider", "claude", "gemini"],
            ),
            model: settings.register(
                "ai.model",
                d.model,
                "Model for Translate and Look it up",
                &["ai", "assistant", "chat", "model", "claude", "opus"],
            ),
            base_url: settings.register(
                "ai.base_url",
                d.base_url,
                "Server for Translate and Look it up",
                &["ai", "assistant", "url", "endpoint", "ollama"],
            ),
            about_user: settings.register(
                "ai.about_user",
                String::new(),
                "About you",
                &["ai", "assistant", "personal", "profile", "context", "me"],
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

pub(crate) fn prefs(cx: &AppContext) -> provider::Prefs {
    let (Some(k), s) = (KEYS.get(), cx.settings.borrow()) else {
        return provider::Prefs::default();
    };
    provider::Prefs {
        kind: s.get(&k.provider),
        model: s.get(&k.model),
        base_url: s.get(&k.base_url),
    }
}

/// The View menu's toggle, for the self-test.
pub(crate) fn test_toggle() {
    panel::toggle();
}

pub(crate) use panel::{
    test_apply, test_composer_gap, test_frames, test_header_offset, test_layout, test_pending, test_pill_heights, test_rows, test_seed,
    test_send,
};

/// The theme changed: the assistant's column follows the sidebar's look.
pub(crate) fn follow_theme() {
    panel::follow_theme();
}

/// Settings > Assistant > About you: what the assistant keeps in mind about the person.
pub(crate) fn about_user(cx: &AppContext) -> String {
    KEYS.get()
        .map(|k| cx.settings.borrow().get(&k.about_user))
        .unwrap_or_default()
}

/// Stores the prefs in the settings file, keeping keys other windows or features wrote.
pub(crate) fn save_prefs(cx: &AppContext, p: &provider::Prefs) {
    let Some(k) = KEYS.get() else { return };
    {
        let mut s = cx.settings.borrow_mut();
        s.set(&k.provider, p.kind);
        s.set(&k.model, p.model.clone());
        s.set(&k.base_url, p.base_url.clone());
    }
    crate::features::settings_ui::commit(cx, &["ai.provider", "ai.model", "ai.base_url"], &[]);
}
