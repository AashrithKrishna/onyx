//! The chat panel's state and choices, free of AppKit so it can be tested.

use onyx_ai::library::{self, Source};
use onyx_ai::{Message, ModelInfo, ProviderConfig, ProviderKind};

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

    /// "Sends to Anthropic, claude-opus-5-5": the panel always shows where text goes.
    pub fn destination(&self) -> String {
        match self.config() {
            Some(c) => format!("Sends to {}, {}", provider_name(self.kind), c.model),
            None => format!("Choose a model for {} in settings", provider_name(self.kind)),
        }
    }
}

const SYSTEM: &str = "You are the assistant in the Onyx web browser. You see only what the user \
sends you, including page text they share. You cannot click, type, open pages or change \
anything. Answer concisely.";

/// The system prompt: Onyx's rules, how to use the user's reading, and what the user said
/// about themselves in Settings (About you), if anything.
pub fn system_prompt(about_user: &str) -> String {
    let mut s = format!("{SYSTEM}\n\n{}", library::LIBRARY_RULES);
    if !about_user.trim().is_empty() {
        s.push_str(&format!("\n\nAbout the user, in their words: {}", about_user.trim()));
    }
    s
}

/// Page text sent with "Ask about this page", in characters.
pub const PAGE_CHARS: usize = 40_000;

/// The page shared with a question.
pub struct Page {
    pub title: String,
    pub url: String,
    pub text: String,
}

struct Turn {
    /// What the transcript shows for the question.
    shown: String,
    sent: Message,
    reply: Option<String>,
    /// Passages the user read that went with the question, numbered from 1.
    sources: Vec<Source>,
    /// An "Organize tabs" turn: its reply is the plan's summary, and it is not sent again as
    /// chat history (the model saw a tab list, not this question).
    plan: bool,
}

/// One conversation. A question is in flight between `ask` and `finish`.
#[derive(Default)]
pub struct Chat {
    turns: Vec<Turn>,
    streaming: Option<String>,
    error: Option<String>,
    /// Settings > About you, sent in the system prompt.
    pub about_user: String,
}

impl Chat {
    pub fn busy(&self) -> bool {
        self.streaming.is_some()
    }

    /// Starts a question and returns the messages to send.
    pub fn ask(&mut self, question: &str, page: Option<Page>) -> Vec<Message> {
        let (shown, sent) = match page {
            Some(p) => {
                let text: String = p.text.chars().take(PAGE_CHARS).collect();
                let title = if p.title.is_empty() { &p.url } else { &p.title };
                (
                    format!("{question}\n(with the page \u{201c}{title}\u{201d})"),
                    format!(
                        "{question}\n\nThe page I am looking at:\nTitle: {}\nURL: {}\n\n{text}",
                        p.title, p.url
                    ),
                )
            }
            None => (question.to_string(), question.to_string()),
        };
        self.push(shown, sent, vec![], false)
    }

    /// A question sent with passages the user read (none is fine: it goes alone).
    pub fn ask_with_sources(&mut self, question: &str, sources: Vec<Source>) -> Vec<Message> {
        let (sent, n) = library::question_with_sources(question, &sources);
        let shown = match n {
            0 => question.to_string(),
            1 => format!("{question}\n(with 1 passage you read)"),
            n => format!("{question}\n(with {n} passages you read)"),
        };
        let mut sources = sources;
        sources.truncate(n);
        self.push(shown, sent, sources, false)
    }

    /// Starts an "Organize tabs" turn. The caller sends its own request (the tab list); the
    /// reply shown is the plan's summary, given to `finish`.
    pub fn begin_plan(&mut self, request: &str) {
        let shown = if request.trim().is_empty() {
            "Organize my tabs".to_string()
        } else {
            format!("Organize my tabs: {}", request.trim())
        };
        let _ = self.push(shown.clone(), shown, vec![], true);
    }

    /// The last turn's sources that its reply cites, in citation order.
    pub fn cited_sources(&self) -> Vec<Source> {
        let Some(t) = self.turns.last() else { return vec![] };
        let Some(r) = &t.reply else { return vec![] };
        library::cited(r, t.sources.len())
            .into_iter()
            .map(|k| t.sources[k - 1].clone())
            .collect()
    }

    fn push(&mut self, shown: String, sent: String, sources: Vec<Source>, plan: bool) -> Vec<Message> {
        self.turns.push(Turn {
            shown,
            sent: Message::user(sent),
            reply: None,
            sources,
            plan,
        });
        self.streaming = Some(String::new());
        self.error = None;
        let mut out = vec![Message::system(system_prompt(&self.about_user))];
        for t in self.turns.iter().filter(|t| !t.plan) {
            out.push(t.sent.clone());
            if let Some(r) = &t.reply {
                out.push(Message::assistant(r.clone()));
            }
        }
        out
    }

    pub fn delta(&mut self, text: &str) {
        if let Some(s) = &mut self.streaming {
            s.push_str(text);
        }
    }

    /// The reply finished (`Ok` with its text) or failed. A failed question stays visible
    /// with the error but is not sent again as history.
    pub fn finish(&mut self, result: Result<String, String>) {
        self.streaming = None;
        match result {
            Ok(text) => {
                if let Some(t) = self.turns.last_mut() {
                    t.reply = Some(text);
                }
            }
            Err(e) => {
                if let Some(t) = self.turns.pop() {
                    self.error = Some(format!("{}\n\n{e}", t.shown));
                }
            }
        }
    }

    pub fn clear(&mut self) {
        let about_user = std::mem::take(&mut self.about_user);
        *self = Chat {
            about_user,
            ..Chat::default()
        };
    }

    pub fn transcript(&self) -> String {
        let mut s = String::new();
        for (i, t) in self.turns.iter().enumerate() {
            s.push_str(&format!("You\n{}\n\n", t.shown));
            let reply = match (&t.reply, &self.streaming) {
                (Some(r), _) => r.as_str(),
                (None, Some(partial)) if i + 1 == self.turns.len() => {
                    if partial.is_empty() { "\u{2026}" } else { partial }
                }
                _ => "",
            };
            s.push_str(&format!("Assistant\n{reply}\n\n"));
            if let Some(r) = &t.reply {
                let cited = library::cited(r, t.sources.len());
                if !cited.is_empty() {
                    s.push_str("Sources\n");
                    for k in cited {
                        s.push_str(&format!("[{k}] {}\n", t.sources[k - 1].label()));
                    }
                    s.push('\n');
                }
            }
        }
        if let Some(e) = &self.error {
            s.push_str(&format!("Couldn\u{2019}t answer\n{e}\n"));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_ai::Role;

    #[test]
    fn defaults_are_claude_opus_and_never_fable() {
        let p = Prefs::default();
        assert_eq!(p.config().unwrap().model, "claude-opus-5-5");
        assert_eq!(p.config().unwrap().kind, ProviderKind::Anthropic);
        assert_eq!(p.destination(), "Sends to Anthropic, claude-opus-5-5");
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
        assert_eq!(p.destination(), "Choose a model for Ollama in settings");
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
    fn chat_streams_keeps_history_and_drops_failed_turns() {
        let mut c = Chat::default();
        let sent = c.ask("hi", None);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].role, Role::System);
        assert!(c.busy());
        assert!(c.transcript().contains("Assistant\n\u{2026}"));
        c.delta("Hel");
        c.delta("lo");
        assert!(c.transcript().contains("Assistant\nHello"));
        c.finish(Ok("Hello".into()));
        assert!(!c.busy());
        let sent = c.ask("again", None);
        assert_eq!(
            sent.iter().map(|m| m.role).collect::<Vec<_>>(),
            [Role::System, Role::User, Role::Assistant, Role::User]
        );
        c.finish(Err("network error".into()));
        assert!(c.transcript().contains("Couldn\u{2019}t answer\nagain"));
        assert_eq!(c.ask("third", None).len(), 4);
        c.clear();
        assert_eq!(c.transcript(), "");
    }

    #[test]
    fn reading_sources_go_with_the_question_and_cited_ones_are_listed() {
        let mut c = Chat {
            about_user: "IB student".into(),
            ..Chat::default()
        };
        let src = |i: usize| Source {
            title: format!("Paper {i}"),
            url: format!("https://p{i}.test/"),
            open_url: format!("https://p{i}.test/#:~:text=x"),
            text: format!("passage {i}"),
        };
        let sent = c.ask_with_sources("what breaks it?", vec![src(1), src(2)]);
        assert!(sent[0].content.contains("About the user, in their words: IB student"));
        assert!(sent[1].content.contains("[2] Paper 2"));
        assert!(c.transcript().contains("what breaks it?\n(with 2 passages you read)"));
        c.finish(Ok("An enzyme [2].".into()));
        assert_eq!(c.cited_sources(), vec![src(2)]);
        assert!(c.transcript().contains("Sources\n[2] Paper 2 (p2.test)\n"));
        c.clear();
        assert_eq!(c.about_user, "IB student");
    }

    #[test]
    fn plan_turns_show_but_are_not_sent_as_history() {
        let mut c = Chat::default();
        c.begin_plan(" by project ");
        c.finish(Ok("Work (2 tabs)".into()));
        assert!(c.transcript().contains("You\nOrganize my tabs: by project\n\nAssistant\nWork (2 tabs)"));
        let sent = c.ask("hi", None);
        assert_eq!(sent.len(), 2, "system and the new question only");
    }

    #[test]
    fn page_question_sends_capped_text_and_shows_title_only() {
        let mut c = Chat::default();
        let page = Page {
            title: "Rust".into(),
            url: "https://rust-lang.org/".into(),
            text: "é".repeat(PAGE_CHARS + 10),
        };
        let sent = c.ask("Summarise this page", Some(page));
        let body = &sent[1].content;
        assert!(body.contains("URL: https://rust-lang.org/"));
        assert_eq!(body.matches('é').count(), PAGE_CHARS);
        let t = c.transcript();
        assert!(t.contains("(with the page \u{201c}Rust\u{201d})"));
        assert!(!t.contains("éé"));
    }
}
