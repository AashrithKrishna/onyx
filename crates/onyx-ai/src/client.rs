use crate::config::{KeyStore, ProviderConfig, ProviderKind};
use crate::stream::{read_ndjson, read_sse};
use crate::tools::ReadOnlyTool;
use crate::transport::{CancelToken, Response, Transport};
use crate::types::{Delta, Error, Message};
use crate::wire;
use std::io::Read;
use std::sync::Arc;

pub struct Client {
    pub(crate) transport: Arc<dyn Transport>,
    pub(crate) keys: Arc<dyn KeyStore>,
}

impl Client {
    pub fn new(transport: Arc<dyn Transport>, keys: Arc<dyn KeyStore>) -> Self {
        Client { transport, keys }
    }

    /// The stored key for this provider, or `MissingApiKey` for providers that need one.
    pub(crate) fn key_for(&self, kind: ProviderKind) -> Result<Option<String>, Error> {
        let key = self.keys.get(kind).filter(|k| !k.is_empty());
        if kind.requires_key() && key.is_none() {
            return Err(Error::MissingApiKey);
        }
        Ok(key)
    }

    /// One streaming request. Returns the assistant message, which may carry tool calls.
    /// Cancellation is checked between records.
    pub fn chat(
        &self,
        cfg: &ProviderConfig,
        messages: &[Message],
        tools: &[ReadOnlyTool],
        cancel: &CancelToken,
        mut on_delta: impl FnMut(Delta),
    ) -> Result<Message, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let key = self.key_for(cfg.kind)?;
        let base = cfg.effective_base_url()?;
        let mut req = wire::build_chat(cfg, &base, key.as_deref(), messages, tools);
        let resp = loop {
            let r = self.transport.send(&req)?;
            if r.status == 400 && cfg.kind == ProviderKind::OpenAiCompatible {
                let mut raw = String::new();
                let _ = r.body.take(4096).read_to_string(&mut raw);
                if let Some(fixed) = req
                    .body
                    .as_deref()
                    .and_then(|b| wire::fix_rejected_body(b, &raw))
                {
                    req.body = Some(fixed); // each fix removes a key, so this loops at most twice
                    continue;
                }
                return Err(Error::Http {
                    status: 400,
                    body: scrub(&raw, key.as_deref()),
                });
            }
            break check(r, key.as_deref())?;
        };
        let mut dec = wire::Decoder::new(cfg.kind);
        let mut feed = |rec: &str| dec.feed(rec, &mut on_delta);
        if cfg.kind == ProviderKind::Ollama {
            read_ndjson(resp.body, cancel, &mut feed)
        } else {
            read_sse(resp.body, cancel, &mut feed)
        }
        .map_err(|e| match (e, key.as_deref()) {
            (Error::Provider(m), Some(k)) => Error::Provider(m.replace(k, "***")),
            (e, _) => e,
        })?;
        dec.finish()
    }
}

pub(crate) fn check(resp: Response, key: Option<&str>) -> Result<Response, Error> {
    if (200..300).contains(&resp.status) {
        return Ok(resp);
    }
    if resp.status == 429 {
        return Err(Error::RateLimited);
    }
    let mut raw = String::new();
    let _ = resp.body.take(4096).read_to_string(&mut raw);
    Err(Error::Http {
        status: resp.status,
        body: scrub(&raw, key),
    })
}

fn scrub(body: &str, key: Option<&str>) -> String {
    let body = match key {
        Some(k) => body.replace(k, "***"),
        None => body.to_string(),
    };
    body.chars().take(500).collect()
}
