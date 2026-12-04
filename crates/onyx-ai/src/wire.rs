//! Per-provider request bodies and stream-record decoders.

use crate::config::{ProviderConfig, ProviderKind};
use crate::stream::Flow;
use crate::tools::ReadOnlyTool;
use crate::transport::{Method, Request};
use crate::types::{Delta, Error, FinishReason, Message, Role, ToolCall, Usage};
use serde_json::{Map, Value, json};

pub fn auth_headers(kind: ProviderKind, key: Option<&str>) -> Vec<(String, String)> {
    let mut h = vec![];
    match (kind, key) {
        (ProviderKind::Gemini, Some(k)) => h.push(("x-goog-api-key".into(), k.into())),
        (ProviderKind::OpenRouter | ProviderKind::OpenAiCompatible, Some(k)) => {
            h.push(("Authorization".into(), format!("Bearer {k}")));
        }
        _ => {}
    }
    h
}

pub fn build_chat(
    cfg: &ProviderConfig,
    base: &str,
    key: Option<&str>,
    messages: &[Message],
    tools: &[ReadOnlyTool],
) -> Request {
    let (url, body) = match cfg.kind {
        ProviderKind::Gemini => (
            format!("{base}/models/{}:streamGenerateContent?alt=sse", cfg.model),
            gemini_body(cfg, messages, tools),
        ),
        ProviderKind::Ollama => (
            format!("{base}/api/chat"),
            ollama_body(cfg, messages, tools),
        ),
        ProviderKind::OpenRouter | ProviderKind::OpenAiCompatible => (
            format!("{base}/chat/completions"),
            openai_body(cfg, messages, tools),
        ),
    };
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    headers.extend(auth_headers(cfg.kind, key));
    Request {
        method: Method::Post,
        url,
        headers,
        body: Some(body.to_string().into_bytes()),
    }
}

fn defs(tools: &[ReadOnlyTool]) -> impl Iterator<Item = (&'static str, &'static str, Value)> + '_ {
    tools
        .iter()
        .map(|t| (t.name(), t.description(), t.schema()))
}

fn openai_tools(tools: &[ReadOnlyTool]) -> Vec<Value> {
    defs(tools)
        .map(|(n, d, p)| json!({"type":"function","function":{"name":n,"description":d,"parameters":p}}))
        .collect()
}

fn openai_body(cfg: &ProviderConfig, messages: &[Message], tools: &[ReadOnlyTool]) -> Value {
    let mut msgs = vec![];
    for m in messages {
        match m.role {
            Role::System | Role::User => {
                msgs.push(json!({"role": if m.role == Role::System {"system"} else {"user"}, "content": m.content}));
            }
            Role::Assistant => {
                let mut o = json!({"role":"assistant"});
                if !m.content.is_empty() || m.tool_calls.is_empty() {
                    o["content"] = json!(m.content);
                }
                if !m.tool_calls.is_empty() {
                    o["tool_calls"] = m
                        .tool_calls
                        .iter()
                        .map(|c| json!({"id":c.id,"type":"function","function":{"name":c.name,"arguments":c.arguments.to_string()}}))
                        .collect();
                }
                msgs.push(o);
            }
            Role::Tool => {
                for r in &m.tool_results {
                    msgs.push(
                        json!({"role":"tool","tool_call_id":r.tool_call_id,"content":r.content}),
                    );
                }
            }
        }
    }
    let mut b = json!({
        "model": cfg.model, "messages": msgs, "stream": true,
        "stream_options": {"include_usage": true}, "temperature": cfg.temperature,
    });
    if let Some(n) = cfg.max_tokens {
        b["max_tokens"] = json!(n);
    }
    if !tools.is_empty() {
        b["tools"] = openai_tools(tools).into();
    }
    b
}

fn ollama_body(cfg: &ProviderConfig, messages: &[Message], tools: &[ReadOnlyTool]) -> Value {
    let mut msgs = vec![];
    for m in messages {
        match m.role {
            Role::System | Role::User => {
                msgs.push(json!({"role": if m.role == Role::System {"system"} else {"user"}, "content": m.content}));
            }
            Role::Assistant => {
                let mut o = json!({"role":"assistant","content":m.content});
                if !m.tool_calls.is_empty() {
                    o["tool_calls"] = m
                        .tool_calls
                        .iter()
                        .map(|c| json!({"function":{"name":c.name,"arguments":c.arguments}}))
                        .collect();
                }
                msgs.push(o);
            }
            Role::Tool => {
                for r in &m.tool_results {
                    msgs.push(json!({"role":"tool","tool_name":r.tool_name,"content":r.content}));
                }
            }
        }
    }
    let mut options = json!({"temperature": cfg.temperature});
    if let Some(n) = cfg.max_tokens {
        options["num_predict"] = json!(n);
    }
    let mut b = json!({"model":cfg.model,"messages":msgs,"stream":true,"options":options});
    if !tools.is_empty() {
        b["tools"] = openai_tools(tools).into();
    }
    b
}

fn gemini_body(cfg: &ProviderConfig, messages: &[Message], tools: &[ReadOnlyTool]) -> Value {
    let mut contents = vec![];
    let mut system: Vec<Value> = vec![];
    for m in messages {
        match m.role {
            Role::System => {
                if !m.content.is_empty() {
                    system.push(json!({"text": m.content}));
                }
            }
            Role::User => contents.push(json!({"role":"user","parts":[{"text":m.content}]})),
            Role::Assistant => {
                let mut parts = vec![];
                if !m.content.is_empty() {
                    parts.push(json!({"text": m.content}));
                }
                for c in &m.tool_calls {
                    let mut p = json!({"functionCall":{"name":c.name,"args":c.arguments}});
                    if let Some(sig) = &c.thought_signature {
                        p["thoughtSignature"] = json!(sig);
                    }
                    parts.push(p);
                }
                if parts.is_empty() {
                    parts.push(json!({"text": ""}));
                }
                contents.push(json!({"role":"model","parts":parts}));
            }
            // All results of one step go back in a single user turn.
            Role::Tool => {
                let parts: Vec<Value> = m
                    .tool_results
                    .iter()
                    .map(|r| {
                        let key = if r.is_error { "error" } else { "content" };
                        json!({"functionResponse":{"id":r.tool_call_id,"name":r.tool_name,"response":{key:r.content}}})
                    })
                    .collect();
                contents.push(json!({"role":"user","parts":parts}));
            }
        }
    }
    let mut gen_cfg = json!({"temperature": cfg.temperature});
    if let Some(n) = cfg.max_tokens {
        gen_cfg["maxOutputTokens"] = json!(n);
    }
    let mut b = json!({"contents":contents,"generationConfig":gen_cfg});
    if !system.is_empty() {
        b["system_instruction"] = json!({"parts":system});
    }
    if !tools.is_empty() {
        // Gemini rejects an OBJECT schema with empty `properties`, so no-argument tools omit it.
        let decls: Vec<Value> = defs(tools)
            .map(|(n, d, p)| {
                let empty = p["properties"].as_object().is_none_or(Map::is_empty);
                if empty {
                    json!({"name":n,"description":d})
                } else {
                    json!({"name":n,"description":d,"parameters":p})
                }
            })
            .collect();
        b["tools"] = json!([{ "function_declarations": decls }]);
    }
    b
}

/// OpenAI's reasoning models reject `max_tokens` and non-default temperatures and name the
/// parameter in the 400. Returns the fixed request body, or None if the error is something else.
pub fn fix_rejected_body(body: &[u8], error_body: &str) -> Option<Vec<u8>> {
    let err: Value = serde_json::from_str(error_body).ok()?;
    let mut b: Value = serde_json::from_slice(body).ok()?;
    let o = b.as_object_mut()?;
    match err["error"]["param"].as_str()? {
        "max_tokens" => {
            let v = o.remove("max_tokens")?;
            o.insert("max_completion_tokens".into(), v);
        }
        "temperature" => {
            o.remove("temperature")?;
        }
        _ => return None,
    }
    Some(b.to_string().into_bytes())
}

#[derive(Default)]
struct Partial {
    id: String,
    name: String,
    args: String,
}

/// Folds stream records into one assistant message, emitting deltas as they appear.
pub struct Decoder {
    kind: ProviderKind,
    text: String,
    partial: Vec<Partial>,
    calls: Vec<ToolCall>,
    usage: Option<Usage>,
    finish: Option<FinishReason>,
    finished: bool,
}

fn trunc(s: &str) -> String {
    s.chars().take(500).collect()
}

impl Decoder {
    pub fn new(kind: ProviderKind) -> Self {
        Decoder {
            kind,
            text: String::new(),
            partial: vec![],
            calls: vec![],
            usage: None,
            finish: None,
            finished: false,
        }
    }

    pub fn feed(&mut self, record: &str, out: &mut dyn FnMut(Delta)) -> Result<Flow, Error> {
        if self.kind != ProviderKind::Ollama && record.trim() == "[DONE]" {
            self.flush_partial(out)?;
            self.finished = true;
            return Ok(Flow::Done);
        }
        let v: Value = serde_json::from_str(record).map_err(|e| Error::Parse(e.to_string()))?;
        if let Some(e) = v.get("error") {
            let msg = e
                .get("message")
                .and_then(Value::as_str)
                .or(e.as_str())
                .unwrap_or("unknown error");
            return Err(Error::Provider(trunc(msg)));
        }
        match self.kind {
            ProviderKind::Gemini => self.gemini(&v, out),
            ProviderKind::Ollama => self.ollama(&v, out),
            _ => self.openai(&v, out)?,
        }
        Ok(if self.kind == ProviderKind::Ollama && self.finished {
            Flow::Done
        } else {
            Flow::Continue
        })
    }

    pub fn finish(self) -> Result<Message, Error> {
        if !self.finished {
            return Err(Error::Truncated);
        }
        let reason = match self.finish {
            Some(FinishReason::MaxTokens) => FinishReason::MaxTokens,
            _ if !self.calls.is_empty() => FinishReason::ToolCalls,
            _ => FinishReason::Stop,
        };
        let mut m = Message::assistant(self.text);
        m.tool_calls = self.calls;
        m.usage = self.usage;
        m.finish_reason = Some(reason);
        Ok(m)
    }

    fn text(&mut self, t: &str, out: &mut dyn FnMut(Delta)) {
        if !t.is_empty() {
            self.text.push_str(t);
            out(Delta::Text(t.to_string()));
        }
    }

    fn call(
        &mut self,
        name: &str,
        args: Value,
        id: Option<&str>,
        sig: Option<&str>,
        out: &mut dyn FnMut(Delta),
    ) {
        let id = id
            .map(str::to_string)
            .unwrap_or_else(|| format!("call_{}", self.calls.len()));
        let c = ToolCall {
            id,
            name: name.into(),
            arguments: args,
            thought_signature: sig.map(str::to_string),
        };
        out(Delta::ToolCall(c.clone()));
        self.calls.push(c);
    }

    fn flush_partial(&mut self, out: &mut dyn FnMut(Delta)) -> Result<(), Error> {
        for p in std::mem::take(&mut self.partial) {
            if p.name.is_empty() {
                continue;
            }
            let args = if p.args.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&p.args)
                    .map_err(|e| Error::Parse(format!("tool arguments: {e}")))?
            };
            let id = (!p.id.is_empty()).then_some(p.id.as_str());
            self.call(&p.name, args, id, None, out);
        }
        Ok(())
    }

    fn openai(&mut self, v: &Value, out: &mut dyn FnMut(Delta)) -> Result<(), Error> {
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(Usage {
                prompt_tokens: u["prompt_tokens"].as_u64().unwrap_or(0),
                completion_tokens: u["completion_tokens"].as_u64().unwrap_or(0),
            });
        }
        let Some(choice) = v["choices"].get(0) else {
            return Ok(());
        };
        let delta = &choice["delta"];
        if let Some(t) = delta["content"].as_str() {
            self.text(t, out);
        }
        for tc in delta["tool_calls"].as_array().into_iter().flatten() {
            let idx = tc["index"].as_u64().unwrap_or(self.partial.len() as u64) as usize;
            if idx > 64 {
                return Err(Error::Parse("tool call index out of range".into()));
            }
            if self.partial.len() <= idx {
                self.partial.resize_with(idx + 1, Partial::default);
            }
            let p = &mut self.partial[idx];
            if let Some(id) = tc["id"].as_str() {
                p.id = id.into();
            }
            if let Some(n) = tc["function"]["name"].as_str() {
                p.name.push_str(n);
            }
            match &tc["function"]["arguments"] {
                Value::String(a) => p.args.push_str(a),
                Value::Object(_) => p.args = tc["function"]["arguments"].to_string(),
                _ => {}
            }
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            if reason == "length" {
                self.partial.clear(); // cut off mid-call: arguments may be incomplete JSON
                self.finish = Some(FinishReason::MaxTokens);
            } else {
                self.flush_partial(out)?;
                self.finish = Some(FinishReason::Stop);
            }
            self.finished = true;
        }
        Ok(())
    }

    fn gemini(&mut self, v: &Value, out: &mut dyn FnMut(Delta)) {
        if let Some(u) = v.get("usageMetadata").filter(|u| u.is_object()) {
            self.usage = Some(Usage {
                prompt_tokens: u["promptTokenCount"].as_u64().unwrap_or(0),
                completion_tokens: u["candidatesTokenCount"].as_u64().unwrap_or(0),
            });
        }
        let Some(cand) = v["candidates"].get(0) else {
            return;
        };
        for part in cand["content"]["parts"].as_array().into_iter().flatten() {
            if part["thought"].as_bool() == Some(true) {
                continue;
            }
            if let Some(t) = part["text"].as_str() {
                self.text(t, out);
            }
            if let Some(fc) = part.get("functionCall") {
                let name = fc["name"].as_str().unwrap_or_default();
                let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                self.call(
                    name,
                    args,
                    fc["id"].as_str(),
                    part["thoughtSignature"].as_str(),
                    out,
                );
            }
        }
        if let Some(r) = cand["finishReason"].as_str() {
            self.finish = Some(if r == "MAX_TOKENS" {
                FinishReason::MaxTokens
            } else {
                FinishReason::Stop
            });
            self.finished = true;
        }
    }

    fn ollama(&mut self, v: &Value, out: &mut dyn FnMut(Delta)) {
        let m = &v["message"];
        if let Some(t) = m["content"].as_str() {
            self.text(t, out);
        }
        for tc in m["tool_calls"].as_array().into_iter().flatten() {
            let f = &tc["function"];
            let args = f.get("arguments").cloned().unwrap_or_else(|| json!({}));
            self.call(
                f["name"].as_str().unwrap_or_default(),
                args,
                None,
                None,
                out,
            );
        }
        if v["done"].as_bool() == Some(true) {
            if v["done_reason"].as_str() == Some("length") {
                self.finish = Some(FinishReason::MaxTokens);
            }
            if v.get("prompt_eval_count").is_some() || v.get("eval_count").is_some() {
                self.usage = Some(Usage {
                    prompt_tokens: v["prompt_eval_count"].as_u64().unwrap_or(0),
                    completion_tokens: v["eval_count"].as_u64().unwrap_or(0),
                });
            }
            self.finished = true;
        }
    }
}
