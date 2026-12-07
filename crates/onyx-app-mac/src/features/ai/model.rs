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

const SYSTEM: &str = "You are the assistant in the Onyx web browser, talking with the person who \
uses it. Reply to them directly as \"you\", like a helpful friend. Never describe them in the \
third person (\"The user is looking for...\") and never restate their request; just answer it. \
Match their tone: a greeting gets a short, friendly greeting back. Keep answers short and plain. \
Only state facts that the shared text or your own knowledge supports; if you don't know, say so. \
You see only what the person sends you, including page text they share. You cannot click, type, \
open pages or change anything. To sort their tabs into folders, they can type \"organize my \
tabs\" or use the Organize tabs button below the message box.";

/// The system prompt: Onyx's rules, how to use the user's reading, and what the user said
/// about themselves in Settings (About you), if anything.
pub fn system_prompt(about_user: &str) -> String {
    let mut s = format!("{SYSTEM}\n\n{}", library::LIBRARY_RULES);
    if !about_user.trim().is_empty() {
        s.push_str(&format!("\n\nAbout the user, in their words: {}", about_user.trim()));
    }
    s
}

/// What a typed message asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Intent {
    /// "organize my tabs by project": Organize tabs, with what followed ("by project").
    Organize(String),
    /// "summarise this page", "what is this article about": the question with the shown page.
    Page,
    /// Greetings and small talk: sent alone, without passages from the person's reading.
    Chat,
    /// Anything else: sent with the passages it finds in the person's reading.
    Ask,
}

/// Words that carry no topic: a message made only of these is small talk.
const SMALL_TALK: &[&str] = &[
    "hi", "hey", "hello", "yo", "sup", "bro", "dude", "man", "whats", "what's", "what", "is", "up",
    "how", "are", "you", "u", "r", "doing", "going", "it", "thanks", "thank", "thx", "ok", "okay",
    "cool", "nice", "good", "great", "morning", "evening", "afternoon", "night", "there", "lol",
    "yes", "no", "yeah", "nope", "please", "pls", "again", "who", "made", "your", "name", "the",
    "a", "and", "so", "well", "hmm", "test", "testing",
];

/// What a typed message asks for: Onyx's own tools when it names one, small talk, or a
/// question.
pub fn intent(message: &str) -> Intent {
    let lower = message.trim().to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .collect();
    let verb = words.iter().position(|w| {
        matches!(
            *w,
            "organize" | "organise" | "sort" | "group" | "tidy" | "clean" | "arrange"
        )
    });
    if let Some(v) = verb
        && let Some(t) = words[v..].iter().position(|w| *w == "tabs" || *w == "tab")
        && t <= 3
    {
        let after = words[v + t + 1..].join(" ");
        return Intent::Organize(after);
    }
    let page_words = ["page", "article", "site", "website", "tab", "post", "video"];
    let pointed = words.windows(2).any(|w| {
        matches!(w[0], "this" | "the" | "current" | "open") && page_words.contains(&w[1])
    });
    if pointed {
        return Intent::Page;
    }
    if words.iter().all(|w| SMALL_TALK.contains(w)) {
        return Intent::Chat;
    }
    Intent::Ask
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
    /// What went with it, shown under it ("with 2 passages you read").
    note: Option<String>,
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
    /// The failed question and why.
    error: Option<(String, String)>,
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
                    (
                        question.to_string(),
                        Some(format!("with the page \u{201c}{title}\u{201d}")),
                    ),
                    format!(
                        "{question}\n\nThe page I am looking at:\nTitle: {}\nURL: {}\n\n{text}",
                        p.title, p.url
                    ),
                )
            }
            None => ((question.to_string(), None), question.to_string()),
        };
        self.push(shown, sent, vec![], false)
    }

    /// A question sent with passages the user read (none is fine: it goes alone).
    pub fn ask_with_sources(&mut self, question: &str, sources: Vec<Source>) -> Vec<Message> {
        let (sent, n) = library::question_with_sources(question, &sources);
        let note = match n {
            0 => None,
            1 => Some("with 1 passage you read".to_string()),
            n => Some(format!("with {n} passages you read")),
        };
        let shown = (question.to_string(), note);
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
        let _ = self.push((shown.clone(), None), shown, vec![], true);
    }

    fn push(
        &mut self,
        (shown, note): (String, Option<String>),
        sent: String,
        sources: Vec<Source>,
        plan: bool,
    ) -> Vec<Message> {
        self.turns.push(Turn {
            shown,
            note,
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
                    self.error = Some((t.shown, e));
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

    /// The conversation as the panel lays it out, in order.
    pub fn blocks(&self) -> Vec<Block> {
        let mut out = vec![];
        for (i, t) in self.turns.iter().enumerate() {
            out.push(Block::Question(t.shown.clone()));
            if let Some(n) = &t.note {
                out.push(Block::Note(n.clone()));
            }
            match (&t.reply, &self.streaming) {
                (Some(r), _) => out.push(Block::Answer(r.clone())),
                (None, Some(partial)) if i + 1 == self.turns.len() => {
                    out.push(Block::Thinking(partial.clone()));
                }
                _ => {}
            }
            if let Some(r) = &t.reply {
                let cited: Vec<SourceLine> = library::cited(r, t.sources.len())
                    .into_iter()
                    .map(|k| SourceLine {
                        label: format!("[{k}] {}", t.sources[k - 1].label()),
                        title: t.sources[k - 1].title.clone(),
                        open_url: t.sources[k - 1].open_url.clone(),
                    })
                    .collect();
                if !cited.is_empty() {
                    out.push(Block::Sources(cited));
                }
            }
        }
        if let Some((q, e)) = &self.error {
            out.push(Block::Question(q.clone()));
            out.push(Block::Error(e.clone()));
        }
        out
    }

    /// The conversation as plain text (VoiceOver's summary and the tests).
    pub fn transcript(&self) -> String {
        let mut s = String::new();
        for b in self.blocks() {
            match b {
                Block::Question(q) => s.push_str(&format!("You\n{q}\n")),
                Block::Note(n) => s.push_str(&format!("({n})\n")),
                Block::Answer(a) => s.push_str(&format!("\nAssistant\n{a}\n\n")),
                Block::Thinking(p) => {
                    let p = if p.is_empty() { "\u{2026}".to_string() } else { p };
                    s.push_str(&format!("\nAssistant\n{p}\n\n"));
                }
                Block::Sources(list) => {
                    s.push_str("Sources\n");
                    for l in list {
                        s.push_str(&format!("{}\n", l.label));
                    }
                    s.push('\n');
                }
                Block::Error(e) => s.push_str(&format!("\nCouldn\u{2019}t answer\n{e}\n")),
            }
        }
        s
    }

    pub fn is_empty(&self) -> bool {
        self.turns.is_empty() && self.error.is_none()
    }
}

/// One piece of the conversation as the panel shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Question(String),
    /// What went with the question.
    Note(String),
    Answer(String),
    /// A reply still arriving (empty before its first words).
    Thinking(String),
    /// The cited passages.
    Sources(Vec<SourceLine>),
    Error(String),
}

/// A cited passage: "[2] Title (host)", and the link that opens it at the passage.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceLine {
    pub label: String,
    pub title: String,
    pub open_url: String,
}

/// How a run of an answer's text is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    Bold,
    Italic,
    Code,
    /// A "#"-style heading line.
    Heading,
}

/// The light Markdown models write, as styled runs: headings, bullets ("• "), numbered lists,
/// **bold**, *italic* and `code`. Anything else stays as written.
pub fn markdown_runs(text: &str) -> Vec<(String, Style)> {
    let mut out: Vec<(String, Style)> = vec![];
    let mut push = |s: &str, st: Style| {
        if s.is_empty() {
            return;
        }
        match out.last_mut() {
            Some((last, l)) if *l == st => last.push_str(s),
            _ => out.push((s.to_string(), st)),
        }
    };
    let lines: Vec<&str> = text.split('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let body = trimmed[hashes..].trim().trim_matches('*');
            push(body, Style::Heading);
        } else {
            let body = match trimmed.get(..2) {
                Some("- " | "* " | "+ ") => {
                    push(indent, Style::Plain);
                    push("\u{2022} ", Style::Plain);
                    &trimmed[2..]
                }
                _ => line,
            };
            inline_runs(body, &mut push);
        }
        if i + 1 < lines.len() {
            push("\n", Style::Plain);
        }
    }
    out
}

fn inline_runs(s: &str, push: &mut impl FnMut(&str, Style)) {
    let mut rest = s;
    while !rest.is_empty() {
        let next = [("**", Style::Bold), ("__", Style::Bold), ("`", Style::Code), ("*", Style::Italic)]
            .into_iter()
            .filter_map(|(m, st)| {
                let at = rest.find(m)?;
                let close = rest[at + m.len()..].find(m)?;
                // "* " is not emphasis, and empty spans are left alone.
                let inner = &rest[at + m.len()..at + m.len() + close];
                (!inner.is_empty() && !inner.starts_with(' ')).then_some((at, m, st, inner))
            })
            .min_by_key(|(at, m, _, _)| (*at, usize::MAX - m.len()));
        match next {
            Some((at, m, st, inner)) => {
                push(&rest[..at], Style::Plain);
                push(inner, st);
                rest = &rest[at + 2 * m.len() + inner.len()..];
            }
            None => {
                push(rest, Style::Plain);
                break;
            }
        }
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

    #[test]
    fn typed_messages_reach_the_right_tool() {
        use super::Intent::*;
        assert_eq!(intent("organize my tabs"), Organize(String::new()));
        assert_eq!(intent("Organise tabs by project."), Organize("by project".into()));
        assert_eq!(intent("can you sort my tabs"), Organize(String::new()));
        assert_eq!(intent("summarize this page"), Page);
        assert_eq!(intent("what is this article about?"), Page);
        assert_eq!(intent("bro whats up"), Chat);
        assert_eq!(intent("Hey, how are you?"), Chat);
        assert_eq!(intent("what did I read about pfas enzymes"), Ask);
        assert_eq!(intent("how do I install onyx updates"), Ask);
    }

    #[test]
    fn the_prompt_speaks_to_the_person() {
        let p = system_prompt("");
        assert!(p.contains("as \"you\""));
        assert!(p.contains("organize my tabs"));
    }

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
        assert!(c.transcript().contains("You\nagain\n\nCouldn\u{2019}t answer\nnetwork error"));
        assert_eq!(
            c.blocks().last(),
            Some(&Block::Error("network error".into()))
        );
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
        assert!(matches!(c.blocks().last(), Some(Block::Sources(s)) if s[0].open_url == src(2).open_url));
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

    #[test]
    fn blocks_lay_out_question_note_answer_and_sources() {
        let mut c = Chat::default();
        assert!(c.is_empty());
        let src = Source {
            title: "Paper".into(),
            url: "https://p.test/".into(),
            open_url: "https://p.test/".into(),
            text: "x".into(),
        };
        c.ask_with_sources("why?", vec![src]);
        assert_eq!(c.blocks().last(), Some(&Block::Thinking(String::new())));
        c.finish(Ok("Because [1].".into()));
        assert_eq!(
            c.blocks(),
            vec![
                Block::Question("why?".into()),
                Block::Note("with 1 passage you read".into()),
                Block::Answer("Because [1].".into()),
                Block::Sources(vec![SourceLine {
                    label: "[1] Paper (p.test)".into(),
                    title: "Paper".into(),
                    open_url: "https://p.test/".into(),
                }]),
            ]
        );
    }

    #[test]
    fn markdown_becomes_styled_runs() {
        use Style::*;
        assert_eq!(
            markdown_runs("## Plan\n- **Work**: `cargo` and *more*\n2 * 3 is 6"),
            vec![
                ("Plan".into(), Heading),
                ("\n\u{2022} ".into(), Plain),
                ("Work".into(), Bold),
                (": ".into(), Plain),
                ("cargo".into(), Code),
                (" and ".into(), Plain),
                ("more".into(), Italic),
                ("\n2 * 3 is 6".into(), Plain),
            ]
        );
        assert_eq!(markdown_runs("plain"), vec![("plain".into(), Plain)]);
        assert_eq!(markdown_runs("**unclosed"), vec![("**unclosed".into(), Plain)]);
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

    #[test]
    fn errors_read_as_plain_words() {
        use onyx_ai::Error;
        assert!(error_text(ProviderKind::Ollama, &Error::Transport("refused".into())).starts_with("Ollama isn't running"));
        assert!(error_text(ProviderKind::Anthropic, &Error::MissingApiKey).starts_with("Anthropic needs an API key"));
    }
}
