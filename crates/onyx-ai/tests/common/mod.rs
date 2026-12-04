#![allow(dead_code)]
use onyx_ai::*;
use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

pub const KEY: &str = "sk-test-123";

/// Hands out canned (status, body) responses in order and records every request.
#[derive(Default)]
pub struct Canned {
    responses: Mutex<VecDeque<(u16, String)>>,
    pub requests: Mutex<Vec<Request>>,
}

impl Canned {
    pub fn new(responses: &[(u16, &str)]) -> Arc<Self> {
        let c = Canned::default();
        *c.responses.lock().unwrap() = responses.iter().map(|(s, b)| (*s, b.to_string())).collect();
        Arc::new(c)
    }
    pub fn body(&self, i: usize) -> serde_json::Value {
        serde_json::from_slice(self.requests.lock().unwrap()[i].body.as_ref().unwrap()).unwrap()
    }
    pub fn request(&self, i: usize) -> Request {
        self.requests.lock().unwrap()[i].clone()
    }
    pub fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Transport for Canned {
    fn send(&self, req: &Request) -> Result<Response, Error> {
        self.requests.lock().unwrap().push(req.clone());
        let (status, body) = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("no canned response left");
        Ok(Response {
            status,
            body: Box::new(Cursor::new(body.into_bytes())),
        })
    }
}

pub fn client(t: &Arc<Canned>) -> Client {
    let keys = MemoryKeyStore::new();
    for k in [
        ProviderKind::Gemini,
        ProviderKind::OpenRouter,
        ProviderKind::OpenAiCompatible,
        ProviderKind::Anthropic,
    ] {
        keys.set(k, KEY).unwrap();
    }
    Client::new(t.clone(), Arc::new(keys))
}

pub fn client_without_keys(t: &Arc<Canned>) -> Client {
    Client::new(t.clone(), Arc::new(MemoryKeyStore::new()))
}

pub fn cfg(kind: ProviderKind) -> ProviderConfig {
    let mut c = ProviderConfig::new(kind, "test-model");
    if kind == ProviderKind::OpenAiCompatible {
        c.base_url = Some("https://llm.example.com/v1".into());
    }
    c
}

/// `data: <json>\n\n` per record.
pub fn sse(records: &[&str]) -> String {
    records.iter().map(|r| format!("data: {r}\n\n")).collect()
}

pub fn ndjson(records: &[&str]) -> String {
    records.iter().map(|r| format!("{r}\n")).collect()
}
