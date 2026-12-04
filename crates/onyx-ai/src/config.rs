use crate::types::Error;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use url::{Host, Url};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    Anthropic,
    Gemini,
    OpenRouter,
    Ollama,
    OpenAiCompatible,
}

impl ProviderKind {
    pub fn default_base_url(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("https://api.anthropic.com/v1"),
            Self::Gemini => Some("https://generativelanguage.googleapis.com/v1beta"),
            Self::OpenRouter => Some("https://openrouter.ai/api/v1"),
            Self::Ollama => Some("http://localhost:11434"),
            Self::OpenAiCompatible => None,
        }
    }
    pub fn requires_key(self) -> bool {
        matches!(self, Self::Anthropic | Self::Gemini | Self::OpenRouter)
    }
}

/// Persisted provider settings. There is deliberately no key field: keys live in a [`KeyStore`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub model: String,
    pub base_url: Option<String>,
    pub temperature: f32,
    pub max_tokens: Option<u32>,
}

impl ProviderConfig {
    pub fn new(kind: ProviderKind, model: impl Into<String>) -> Self {
        ProviderConfig {
            kind,
            model: model.into(),
            base_url: None,
            temperature: 0.7,
            max_tokens: None,
        }
    }

    /// The base URL without a trailing slash. Must be https unless the host is loopback.
    pub fn effective_base_url(&self) -> Result<String, Error> {
        let raw = match (&self.base_url, self.kind.default_base_url()) {
            (Some(u), _) if !u.trim().is_empty() => u.trim(),
            (_, Some(d)) => d,
            _ => return Err(Error::MissingBaseUrl),
        };
        let url = Url::parse(raw).map_err(|_| Error::InsecureUrl(raw.to_string()))?;
        let loopback = match url.host() {
            Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
            return Err(Error::InsecureUrl(raw.to_string()));
        }
        Ok(raw.trim_end_matches('/').to_string())
    }
}

/// The mac app implements this with the Keychain.
pub trait KeyStore: Send + Sync {
    fn get(&self, kind: ProviderKind) -> Option<String>;
    fn set(&self, kind: ProviderKind, key: &str) -> Result<(), Error>;
    fn delete(&self, kind: ProviderKind) -> Result<(), Error>;
}

#[derive(Default)]
pub struct MemoryKeyStore(Mutex<HashMap<ProviderKind, String>>);

impl MemoryKeyStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for MemoryKeyStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryKeyStore(<redacted>)")
    }
}

impl KeyStore for MemoryKeyStore {
    fn get(&self, kind: ProviderKind) -> Option<String> {
        self.0.lock().ok()?.get(&kind).cloned()
    }
    fn set(&self, kind: ProviderKind, key: &str) -> Result<(), Error> {
        self.0
            .lock()
            .map_err(|e| Error::KeyStore(e.to_string()))?
            .insert(kind, key.to_string());
        Ok(())
    }
    fn delete(&self, kind: ProviderKind) -> Result<(), Error> {
        self.0
            .lock()
            .map_err(|e| Error::KeyStore(e.to_string()))?
            .remove(&kind);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_json_has_no_key_field() {
        let c = ProviderConfig::new(ProviderKind::Gemini, "gemini-2.5-flash");
        let s = serde_json::to_string(&c).unwrap();
        assert!(!s.to_lowercase().contains("key"));
        assert_eq!(serde_json::from_str::<ProviderConfig>(&s).unwrap(), c);
    }

    #[test]
    fn defaults_per_kind() {
        let url = |k| ProviderConfig::new(k, "m").effective_base_url();
        assert_eq!(
            url(ProviderKind::Gemini).unwrap(),
            "https://generativelanguage.googleapis.com/v1beta"
        );
        assert_eq!(
            url(ProviderKind::OpenRouter).unwrap(),
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(url(ProviderKind::Ollama).unwrap(), "http://localhost:11434");
        assert!(matches!(
            url(ProviderKind::OpenAiCompatible),
            Err(Error::MissingBaseUrl)
        ));
    }

    #[test]
    fn http_remote_is_rejected_but_loopback_is_allowed() {
        let with = |u: &str| {
            let mut c = ProviderConfig::new(ProviderKind::OpenAiCompatible, "m");
            c.base_url = Some(u.into());
            c.effective_base_url()
        };
        assert!(matches!(
            with("http://example.com/v1"),
            Err(Error::InsecureUrl(_))
        ));
        assert!(matches!(
            with("ftp://localhost/v1"),
            Err(Error::InsecureUrl(_))
        ));
        assert!(matches!(with("not a url"), Err(Error::InsecureUrl(_))));
        assert_eq!(
            with("http://localhost:1234/v1").unwrap(),
            "http://localhost:1234/v1"
        );
        assert!(with("http://127.0.0.1:8080").is_ok());
        assert!(with("http://[::1]:1").is_ok());
        assert_eq!(
            with("https://example.com/v1/").unwrap(),
            "https://example.com/v1"
        );
    }

    #[test]
    fn memory_key_store_round_trip_and_debug_is_redacted() {
        let s = MemoryKeyStore::new();
        assert_eq!(s.get(ProviderKind::Gemini), None);
        s.set(ProviderKind::Gemini, "sk-test-123").unwrap();
        assert_eq!(s.get(ProviderKind::Gemini).as_deref(), Some("sk-test-123"));
        assert!(!format!("{s:?}").contains("sk-test-123"));
        s.delete(ProviderKind::Gemini).unwrap();
        assert_eq!(s.get(ProviderKind::Gemini), None);
    }
}
