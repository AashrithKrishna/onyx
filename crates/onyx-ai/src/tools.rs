use crate::client::Client;
use crate::config::ProviderConfig;
use crate::transport::CancelToken;
use crate::types::{Delta, Error, Message, ToolCall, ToolResult};
use serde_json::{Value, json};

pub const MAX_TOOL_RESULT_CHARS: usize = 40_000;
const MAX_STEPS: usize = 8;

/// The only tools the model can name. Acting tools (click, fill, navigate, tabs, JS) arrive in
/// step 15 and must not appear here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyTool {
    ReadPageContent,
    SummarizePage,
    SearchInPage,
    GetSelectedText,
    GetTabList,
}

impl ReadOnlyTool {
    pub const ALL: [ReadOnlyTool; 5] = [
        Self::ReadPageContent,
        Self::SummarizePage,
        Self::SearchInPage,
        Self::GetSelectedText,
        Self::GetTabList,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ReadPageContent => "readPageContent",
            Self::SummarizePage => "summarizePage",
            Self::SearchInPage => "searchInPage",
            Self::GetSelectedText => "getSelectedText",
            Self::GetTabList => "getTabList",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::ReadPageContent => {
                "Read the text content of the current page, including title, URL, and body text"
            }
            Self::SummarizePage => "Get the full text content of the page for summarization",
            Self::SearchInPage => {
                "Search for text on the current page and return matches with surrounding context"
            }
            Self::GetSelectedText => "Get the currently selected text on the page",
            Self::GetTabList => "Get a list of all open tabs with their titles and URLs",
        }
    }

    /// JSON schema for the tool's arguments.
    pub fn schema(self) -> Value {
        match self {
            Self::ReadPageContent => json!({"type":"object","properties":{
                "maxLength":{"type":"integer","description":"Maximum character length to return (default: 8000)"},
                "selector":{"type":"string","description":"Optional CSS selector to read content from a specific element"}}}),
            Self::SearchInPage => json!({"type":"object","properties":{
                "query":{"type":"string","description":"Text to search for on the page"}},"required":["query"]}),
            Self::SummarizePage | Self::GetSelectedText | Self::GetTabList => {
                json!({"type":"object","properties":{}})
            }
        }
    }
}

/// Implemented by the app. Runs on the caller's thread; the app decides how to reach the page and
/// must refuse in private windows unless the user opted in.
pub trait ToolHost {
    fn call(&self, tool: ReadOnlyTool, args: &Value) -> Result<String, String>;
}

fn cap(s: String) -> String {
    match s.char_indices().nth(MAX_TOOL_RESULT_CHARS) {
        Some((i, _)) => format!("{}\n[truncated]", &s[..i]),
        None => s,
    }
}

fn run_call(host: &dyn ToolHost, c: &ToolCall) -> ToolResult {
    let (content, is_error) = match ReadOnlyTool::from_name(&c.name) {
        None => (format!("Unknown tool: {}", c.name), true),
        Some(t) => match host.call(t, &c.arguments) {
            Ok(s) => (cap(s), false),
            Err(e) => (cap(e), true),
        },
    };
    ToolResult {
        tool_call_id: c.id.clone(),
        tool_name: c.name.clone(),
        content,
        is_error,
    }
}

impl Client {
    /// Streams, runs requested tools through `host`, feeds results back, and repeats until the
    /// model answers without calling a tool. Returns the new messages: assistant turns and tool
    /// results, ending with the final assistant reply.
    pub fn chat_with_tools(
        &self,
        cfg: &ProviderConfig,
        messages: &[Message],
        host: &dyn ToolHost,
        cancel: &CancelToken,
        mut on_delta: impl FnMut(Delta),
    ) -> Result<Vec<Message>, Error> {
        let mut convo = messages.to_vec();
        let mut new = vec![];
        for _ in 0..MAX_STEPS {
            let reply = self.chat(cfg, &convo, &ReadOnlyTool::ALL, cancel, &mut on_delta)?;
            let calls = reply.tool_calls.clone();
            convo.push(reply.clone());
            new.push(reply);
            if calls.is_empty() {
                return Ok(new);
            }
            let mut results = vec![];
            for c in &calls {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                results.push(run_call(host, c));
            }
            let m = Message::tool(results);
            convo.push(m.clone());
            new.push(m);
        }
        Err(Error::TooManySteps)
    }
}
