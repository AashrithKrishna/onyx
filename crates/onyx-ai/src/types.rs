use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    /// Gemini's opaque `thoughtSignature`; Gemini 3 rejects a replayed call without it.
    pub thought_signature: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    pub tool_call_id: String,
    pub tool_name: String,
    pub content: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub role: Role,
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_results: Vec<ToolResult>,
    pub usage: Option<Usage>,
    pub finish_reason: Option<FinishReason>,
    /// Anthropic only: the assistant turn's content blocks as received (thinking blocks and
    /// their signatures included), replayed unchanged in later requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_content: Option<Value>,
}

impl Message {
    fn new(role: Role, content: impl Into<String>) -> Self {
        Message {
            role,
            content: content.into(),
            tool_calls: vec![],
            tool_results: vec![],
            usage: None,
            finish_reason: None,
            provider_content: None,
        }
    }
    pub fn system(content: impl Into<String>) -> Self {
        Self::new(Role::System, content)
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self::new(Role::User, content)
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::new(Role::Assistant, content)
    }
    pub fn tool(results: Vec<ToolResult>) -> Self {
        Message {
            tool_results: results,
            ..Self::new(Role::Tool, "")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FinishReason {
    Stop,
    ToolCalls,
    MaxTokens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

/// What `on_delta` receives while a reply streams. Text is incremental, not "reply so far".
#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Text(String),
    /// A fully assembled call, emitted once.
    ToolCall(ToolCall),
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("missing API key")]
    MissingApiKey,
    #[error("this provider needs a base URL")]
    MissingBaseUrl,
    #[error("base URL must use https unless it is localhost: {0}")]
    InsecureUrl(String),
    #[error("HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("rate limited, try again later")]
    RateLimited,
    #[error("network error: {0}")]
    Transport(String),
    #[error("could not parse response: {0}")]
    Parse(String),
    #[error("provider error: {0}")]
    Provider(String),
    #[error("stream ended before the reply was complete")]
    Truncated,
    #[error("cancelled")]
    Cancelled,
    #[error("tool loop did not finish within the step limit")]
    TooManySteps,
    #[error("key store: {0}")]
    KeyStore(String),
}
