use crate::client::{Client, check};
use crate::config::{ProviderConfig, ProviderKind};
use crate::transport::{Method, Request};
use crate::types::Error;
use crate::wire::auth_headers;
use serde_json::Value;
use std::io::Read;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
}

impl Client {
    /// The provider's model list, sorted by name.
    pub fn list_models(&self, cfg: &ProviderConfig) -> Result<Vec<ModelInfo>, Error> {
        let key = self.key_for(cfg.kind)?;
        let base = cfg.effective_base_url()?;
        let url = match cfg.kind {
            ProviderKind::Gemini => format!("{base}/models?pageSize=1000"),
            ProviderKind::Ollama => format!("{base}/api/tags"),
            ProviderKind::Anthropic => format!("{base}/models?limit=1000"),
            _ => format!("{base}/models"),
        };
        let req = Request {
            method: Method::Get,
            url,
            headers: auth_headers(cfg.kind, key.as_deref()),
            body: None,
        };
        let resp = check(self.transport.send(&req)?, key.as_deref())?;
        let mut raw = Vec::new();
        resp.body
            .take(8 << 20)
            .read_to_end(&mut raw)
            .map_err(|e| Error::Transport(e.to_string()))?;
        let v: Value = serde_json::from_slice(&raw).map_err(|e| Error::Parse(e.to_string()))?;
        let mut out = parse_models(cfg.kind, &v)?;
        out.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        Ok(out)
    }
}

fn parse_models(kind: ProviderKind, v: &Value) -> Result<Vec<ModelInfo>, Error> {
    let list_key = match kind {
        ProviderKind::Gemini | ProviderKind::Ollama => "models",
        _ => "data",
    };
    let items = v[list_key]
        .as_array()
        .ok_or_else(|| Error::Parse(format!("missing `{list_key}` array")))?;
    let mut out = vec![];
    for m in items {
        let (id, name) = match kind {
            ProviderKind::Gemini => {
                let can_chat = m["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x == "generateContent"));
                let Some(raw) = m["name"].as_str().filter(|_| can_chat) else {
                    continue;
                };
                let id = raw.strip_prefix("models/").unwrap_or(raw);
                (id, m["displayName"].as_str().unwrap_or(id))
            }
            ProviderKind::Ollama => {
                let Some(n) = m["name"].as_str() else {
                    continue;
                };
                (n, n)
            }
            _ => {
                let Some(id) = m["id"].as_str() else { continue };
                let name = m["name"].as_str().or(m["display_name"].as_str());
                (id, name.unwrap_or(id))
            }
        };
        out.push(ModelInfo {
            id: id.into(),
            name: name.into(),
        });
    }
    Ok(out)
}
