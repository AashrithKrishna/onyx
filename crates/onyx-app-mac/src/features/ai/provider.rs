//! The cloud or local AI provider that Translate and Look it up use (Settings > Assistant, and
//! the assistant panel's settings card, where its API key goes in the Keychain). The assistant
//! itself uses Apple Intelligence (`apple.rs`).

use onyx_ai::{ModelInfo, ProviderConfig, ProviderKind};

/// Providers in the order the picker lists them, with their names.
pub const PROVIDERS: [(ProviderKind, &str); 5] = [
    (ProviderKind::Anthropic, "Anthropic"),
    (ProviderKind::Gemini, "Google Gemini"),
    (ProviderKind::OpenRouter, "OpenRouter"),
    (ProviderKind::Ollama, "Ollama"),
    (ProviderKind::OpenAiCompatible, "OpenAI-compatible"),
];

pub fn provider_name(kind: ProviderKind) -> &'static str {
    PROVIDERS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or("", |(_, n)| n)
}

/// The model picker's built-in list for a provider; others come from "Load models".
pub fn suggested_models(kind: ProviderKind) -> &'static [&'static str] {
    match kind {
        ProviderKind::Anthropic => &["claude-opus-5-5", "claude-sonnet-5-5"],
        _ => &[],
    }
}

/// Fable models are never offered or sent (the user's rule).
pub fn allowed_model(id: &str) -> bool {
    !id.to_ascii_lowercase().contains("fable")
}

pub fn visible_models(list: Vec<ModelInfo>) -> Vec<ModelInfo> {
    list.into_iter().filter(|m| allowed_model(&m.id)).collect()
}

/// The Keychain account that holds a provider's API key.
pub fn key_account(kind: ProviderKind) -> String {
    let name = serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    format!("ai.{name}")
}

/// What the `ai.*` settings hold. The API key is not here: it lives in the Keychain.
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub kind: ProviderKind,
    pub model: String,
    pub base_url: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            kind: ProviderKind::Anthropic,
            model: "claude-opus-5-5".into(),
            base_url: String::new(),
        }
    }
}

impl Prefs {
    /// The request config. A blank or Fable model falls back to the provider's first
    /// suggestion; `None` when there is none to fall back to.
    pub fn config(&self) -> Option<ProviderConfig> {
        let model = Some(self.model.trim())
            .filter(|m| !m.is_empty() && allowed_model(m))
            .or_else(|| suggested_models(self.kind).first().copied())?;
        let mut c = ProviderConfig::new(self.kind, model);
        c.base_url = Some(self.base_url.trim().to_string()).filter(|u| !u.is_empty());
        Some(c)
    }

}

/// When the panel opens: if the assistant still has its untouched defaults (Anthropic with no
/// key saved) and Ollama on this Mac has models, use Ollama's first one. With Ollama already
/// chosen but no usable model, pick its first. `None`: keep what is set.
pub fn auto_ollama(p: &Prefs, has_key: bool, ollama_models: &[String]) -> Option<Prefs> {
    let first = ollama_models.iter().find(|m| allowed_model(m))?;
    let untouched = *p == Prefs::default() && !has_key;
    let ollama_without_model =
        p.kind == ProviderKind::Ollama && !ollama_models.iter().any(|m| *m == p.model.trim());
    (untouched || ollama_without_model).then(|| Prefs {
        kind: ProviderKind::Ollama,
        model: first.clone(),
        base_url: if p.kind == ProviderKind::Ollama { p.base_url.clone() } else { String::new() },
    })
}

/// A request's error in plain words, for the provider it went to.
pub fn error_text(kind: ProviderKind, e: &onyx_ai::Error) -> String {
    use onyx_ai::Error;
    match e {
        Error::MissingApiKey => format!(
            "{} needs an API key. Add one in the assistant's settings, or choose Ollama to use a model on this Mac.",
            provider_name(kind)
        ),
        Error::Transport(_) if kind == ProviderKind::Ollama => {
            "Ollama isn't running. Open the Ollama app, then ask again.".into()
        }
        Error::Http { status: 404, .. } if kind == ProviderKind::Ollama => {
            "Ollama doesn't have that model. Choose one in the assistant's settings.".into()
        }
        Error::Http { status: 401 | 403, .. } => {
            format!("{} didn't accept the API key. Check it in the assistant's settings.", provider_name(kind))
        }
        Error::Transport(_) => "Couldn't reach the provider. Check your connection.".into(),
        Error::Cancelled => "Stopped.".into(),
        e => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_claude_opus_and_never_fable() {
        let p = Prefs::default();
        assert_eq!(p.config().unwrap().model, "claude-opus-5-5");
        assert_eq!(p.config().unwrap().kind, ProviderKind::Anthropic);
        assert!(suggested_models(ProviderKind::Anthropic).contains(&"claude-sonnet-5-5"));
        for k in PROVIDERS.map(|(k, _)| k) {
            assert!(suggested_models(k).iter().all(|m| allowed_model(m)));
        }
        let fable = Prefs {
            model: "claude-fable-5-2".into(),
            ..Prefs::default()
        };
        assert_eq!(fable.config().unwrap().model, "claude-opus-5-5");
        let list = visible_models(vec![
            ModelInfo {
                id: "claude-fable-5-2".into(),
                name: "Claude Fable 5.2".into(),
            },
            ModelInfo {
                id: "anthropic/Claude-FABLE-5".into(),
                name: "x".into(),
            },
            ModelInfo {
                id: "claude-opus-5-5".into(),
                name: "Claude Opus 5.5".into(),
            },
        ]);
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn provider_without_model_has_no_config() {
        let p = Prefs {
            kind: ProviderKind::Ollama,
            model: " ".into(),
            base_url: " http://localhost:11434 ".into(),
        };
        assert!(p.config().is_none());
        let p = Prefs {
            model: "llama3".into(),
            ..p
        };
        assert_eq!(
            p.config().unwrap().base_url.as_deref(),
            Some("http://localhost:11434")
        );
    }

    #[test]
    fn key_accounts_per_provider() {
        assert_eq!(key_account(ProviderKind::Anthropic), "ai.anthropic");
        assert_eq!(
            key_account(ProviderKind::OpenAiCompatible),
            "ai.openAiCompatible"
        );
    }

    #[test]
    fn errors_read_as_plain_words() {
        use onyx_ai::Error;
        assert!(error_text(ProviderKind::Ollama, &Error::Transport("refused".into())).starts_with("Ollama isn't running"));
        assert!(error_text(ProviderKind::Anthropic, &Error::MissingApiKey).starts_with("Anthropic needs an API key"));
    }

    #[test]
    fn ollama_is_picked_only_for_untouched_defaults_or_a_missing_model() {
        let models = vec!["llama3.2:latest".to_string()];
        let picked = auto_ollama(&Prefs::default(), false, &models).unwrap();
        assert_eq!((picked.kind, picked.model.as_str()), (ProviderKind::Ollama, "llama3.2:latest"));
        // A saved key or a changed choice is the person's: left alone.
        assert_eq!(auto_ollama(&Prefs::default(), true, &models), None);
        let sonnet = Prefs { model: "claude-sonnet-5-5".into(), ..Prefs::default() };
        assert_eq!(auto_ollama(&sonnet, false, &models), None);
        // Ollama chosen with a model it doesn't have: its first, keeping the server.
        let stale = Prefs {
            kind: ProviderKind::Ollama,
            model: "gone".into(),
            base_url: "http://localhost:9999".into(),
        };
        let fixed = auto_ollama(&stale, false, &models).unwrap();
        assert_eq!((fixed.model.as_str(), fixed.base_url.as_str()), ("llama3.2:latest", "http://localhost:9999"));
        let ok = Prefs { model: "llama3.2:latest".into(), ..stale };
        assert_eq!(auto_ollama(&ok, false, &models), None);
        assert_eq!(auto_ollama(&Prefs::default(), false, &[]), None);
    }
}
