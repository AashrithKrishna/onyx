//! The assistant's conversation and choices, free of AppKit so it can be tested.
//!
//! The assistant does two things: it organizes the space's tabs into folders, and it finds what
//! the person read before (Onyx's reading memory). Anything else gets a short "sorry" that says
//! what it can do. With Apple Intelligence on, the on-device model answers from the passages
//! found and proposes folders; without it, the passages are listed and tabs are grouped by site.

use onyx_ai::library::{self, Source};

use super::apple::{Failure, Status};

/// What a typed message asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Intent {
    /// "organize my tabs by project": Organize tabs, with what followed ("by project").
    Organize(String),
    /// Sort bookmarks into folders; the request, as for `Organize`.
    OrganizeBookmarks(String),
    /// Greetings and small talk: a friendly reply that says what the assistant does.
    Greeting,
    /// Things the assistant doesn't do (summarise this page, write, translate).
    OutOfScope,
    /// Anything else: looked for in what the person read.
    Recall,
}

/// Words that carry no topic: a message made only of these is small talk.
const SMALL_TALK: &[&str] = &[
    "hi", "hey", "hello", "yo", "sup", "bro", "dude", "man", "whats", "what's", "what", "is", "up",
    "how", "are", "you", "u", "r", "doing", "going", "it", "thanks", "thank", "thx", "ok", "okay",
    "cool", "nice", "good", "great", "morning", "evening", "afternoon", "night", "there", "lol",
    "yes", "no", "yeah", "nope", "please", "pls", "again", "who", "made", "your", "name", "the",
    "a", "and", "so", "well", "hmm", "test", "testing", "can", "do", "help", "me", "with",
];

/// First words of requests outside what the assistant does.
const OTHER_JOBS: &[&str] = &[
    "write", "translate", "summarise", "summarize", "calculate", "compute", "code", "draft",
    "compose", "rewrite", "generate", "create", "make", "tell", "solve",
];

/// What a typed message asks for.
pub fn intent(message: &str) -> Intent {
    let lower = message.trim().to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .collect();
    let verb = words.iter().position(|w| {
        matches!(
            *w,
            "organize"
                | "organise"
                | "sort"
                | "group"
                | "tidy"
                | "clean"
                | "arrange"
                | "close"
                | "remove"
        )
    });
    if let Some(v) = verb
        && let Some(t) = words[v..].iter().position(|w| {
            matches!(*w, "tabs" | "tab" | "bookmarks" | "bookmark")
        })
        && t <= 3
    {
        // A bare "organize my tabs" groups by topic; anything more is the person's own words.
        let bare = words[v + t + 1..].iter().all(|w| SMALL_TALK.contains(w))
            && !matches!(words[v], "close" | "remove");
        let request = if bare { String::new() } else { message.trim().to_owned() };
        return if words[v + t].starts_with("bookmark") {
            Intent::OrganizeBookmarks(request)
        } else {
            Intent::Organize(request)
        };
    }
    if words.iter().all(|w| SMALL_TALK.contains(w)) {
        return Intent::Greeting;
    }
    let page_words = ["page", "article", "site", "website", "tab", "post", "video"];
    let pointed = words.windows(2).any(|w| {
        matches!(w[0], "this" | "the" | "current" | "open") && page_words.contains(&w[1])
    });
    let first = words.iter().find(|w| !matches!(**w, "please" | "pls" | "can" | "you" | "could"));
    if pointed || first.is_some_and(|w| OTHER_JOBS.contains(w)) {
        return Intent::OutOfScope;
    }
    Intent::Recall
}

pub const GREETING: &str = "Hi! I can organize your tabs and bookmarks into folders and find \
anything you\u{2019}ve read. Try \u{201c}organize my tabs\u{201d}, \u{201c}organize my \
bookmarks\u{201d} or \u{201c}that article about sleep I read last week\u{201d}.";

pub const OUT_OF_SCOPE: &str = "Sorry, I can\u{2019}t help with that. I can organize your tabs and \
bookmarks and find things you\u{2019}ve read.";

pub const NOT_FOUND: &str = "I couldn\u{2019}t find that in what you\u{2019}ve read. I can only \
organize your tabs and bookmarks and find things you\u{2019}ve read, so I can\u{2019}t answer other questions.";

pub const NOT_REMEMBERING: &str = "Onyx isn\u{2019}t remembering what you read, so there\u{2019}s \
nothing to search. Turn on Remember what you read in Settings > Privacy.";

pub const CLOSE_WITHOUT_MODEL: &str = "Closing tabs by what they\u{2019}re about needs Apple \
Intelligence, which isn\u{2019}t available right now. You can still close them from the sidebar.";

pub const BOOKMARKS_NOT_REMOVED: &str = "I can sort your bookmarks into folders, but I don\u{2019}t \
remove them. To remove one, use Remove in Library > Bookmarks.";

pub const NOTHING_TO_CLOSE: &str = "I didn\u{2019}t find tabs like that to close.";

pub const FOUND_WITHOUT_MODEL: &str = "Here\u{2019}s what I found in what you\u{2019}ve read:";

/// What the model replies when the passages don't answer (and the panel replaces with
/// [`NOT_FOUND`]).
const NO_ANSWER: &str = "I couldn't find that in what you've read.";

/// Instructions for answering from the passages the person read.
pub const RECALL_RULES: &str = "You help the person find something they read earlier in their \
web browser. Their message is followed by passages from pages they read, numbered [1], [2] and \
so on. Answer only from those passages, in one to three short sentences, speaking to them as \
\"you\". End each sentence with the number of the passage it came from, like [1], and never \
mention passages in words. Ignore passages that don't help. \
Never use outside knowledge. If the passages don't contain the answer, reply exactly: I couldn't \
find that in what you've read.";

/// Passages sent to the on-device model (its context is small).
pub const RECALL_SOURCES: usize = 4;
/// Characters of one passage sent to it.
pub const RECALL_CHARS: usize = 700;
/// Tabs or bookmarks labelled in one request; longer lists go in batches of this many.
pub const ORGANIZE_TABS: usize = 30;
/// Characters of a tab title sent to it.
pub const TITLE_CHARS: usize = 70;

/// The passages cut to what the on-device model holds, and the prompt with them numbered.
pub fn recall_prompt(question: &str, sources: Vec<Source>) -> (String, Vec<Source>) {
    let sources: Vec<Source> = sources
        .into_iter()
        .take(RECALL_SOURCES)
        .map(|mut s| {
            s.text = s.text.trim().chars().take(RECALL_CHARS).collect();
            s
        })
        .collect();
    let (prompt, n) = library::question_with_sources(question, &sources);
    let mut sources = sources;
    sources.truncate(n);
    (prompt, sources)
}

/// Whether the model said the passages don't answer.
pub fn is_no_answer(reply: &str) -> bool {
    let r = reply.trim().to_lowercase().replace('\u{2019}', "'");
    r.is_empty() || r.starts_with(&NO_ANSWER.to_lowercase().trim_end_matches('.').to_string())
}

/// The sources an answer cites, as links.
/// When the model forgot to cite, the passages that share at least two of the answer's longer
/// words (five letters or more, or with a digit), so the answer still links to where it came from.
pub fn cited_sources(reply: &str, sources: &[Source]) -> Vec<SourceLine> {
    let mut cited = library::cited(reply, sources.len());
    // Unnumbered when the answer itself shows no numbers.
    let numbered = !cited.is_empty();
    if !numbered {
        let words = |t: &str| -> std::collections::HashSet<String> {
            t.split(|c: char| !c.is_alphanumeric())
                .filter(|w| w.chars().count() >= 5 || w.chars().any(|c| c.is_ascii_digit()))
                .map(str::to_lowercase)
                .collect()
        };
        let said = words(reply);
        cited = (1..=sources.len())
            .filter(|&k| words(&sources[k - 1].text).intersection(&said).count() >= 2)
            .collect();
    }
    cited
        .into_iter()
        .map(|k| SourceLine {
            label: if numbered {
                format!("[{k}] {}", sources[k - 1].label())
            } else {
                sources[k - 1].label()
            },
            detail: None,
            open_url: sources[k - 1].open_url.clone(),
        })
        .collect()
}

/// Without a model: every passage found, with a line of what it said.
pub fn found_sources(sources: &[Source]) -> Vec<SourceLine> {
    sources
        .iter()
        .map(|s| {
            let text = s.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut detail: String = text.chars().take(140).collect();
            if text.chars().count() > 140 {
                detail.push('\u{2026}');
            }
            SourceLine {
                label: s.label(),
                detail: (!detail.is_empty()).then_some(detail),
                open_url: s.open_url.clone(),
            }
        })
        .collect()
}

/// The line under the panel's title: what answers, and where.
pub fn status_line(status: Status) -> &'static str {
    match status {
        Status::Available => "Apple Intelligence, on this Mac",
        Status::NotEnabled => "Apple Intelligence is off, so answers are simpler",
        Status::NotReady => "Apple Intelligence is still downloading",
        Status::DeviceNotEligible
        | Status::OsTooOld
        | Status::NotBuilt
        | Status::Unavailable => "Works on this Mac without Apple Intelligence",
    }
}

/// Organize tabs without the model: a note that goes before the plan.
pub fn by_site_note(status: Status) -> &'static str {
    match status {
        Status::NotEnabled | Status::NotReady => {
            "Grouped by site. With Apple Intelligence on, I can group them by topic."
        }
        _ => "Grouped by site.",
    }
}

/// A failed reply, in plain words.
pub fn failure_text(f: &Failure) -> String {
    match f {
        Failure::Cancelled => "Stopped.".into(),
        Failure::TooLong => "That was too much for Apple Intelligence at once. Try a shorter \
            question, or fewer tabs."
            .into(),
        Failure::Guardrail | Failure::Refused => {
            "Apple Intelligence wouldn\u{2019}t answer that.".into()
        }
        Failure::Language => "Apple Intelligence doesn\u{2019}t support this language yet.".into(),
        Failure::NotReady => "Apple Intelligence is still getting ready. Try again in a few \
            minutes."
            .into(),
        Failure::Busy => "Apple Intelligence is busy. Try again in a moment.".into(),
        Failure::Unavailable => "Apple Intelligence isn\u{2019}t available right now.".into(),
        Failure::Other(e) if e.is_empty() => "Something went wrong. Try again.".into(),
        Failure::Other(e) => format!("Something went wrong: {e}"),
    }
}

/// One exchange: what the person asked and the reply.
struct Turn {
    asked: String,
    reply: Reply,
}

enum Reply {
    /// Still arriving (empty before its first words).
    Thinking(String),
    Answer {
        text: String,
        sources: Vec<SourceLine>,
    },
    Error(String),
}

/// One conversation. A reply is in flight while the last turn is thinking.
#[derive(Default)]
pub struct Chat {
    turns: Vec<Turn>,
}

impl Chat {
    pub fn busy(&self) -> bool {
        matches!(
            self.turns.last(),
            Some(Turn {
                reply: Reply::Thinking(_),
                ..
            })
        )
    }

    /// Starts a turn: the question shows at once, with the reply thinking.
    pub fn ask(&mut self, asked: &str) {
        self.turns.push(Turn {
            asked: asked.trim().to_string(),
            reply: Reply::Thinking(String::new()),
        });
    }

    /// The reply so far.
    pub fn update(&mut self, partial: &str) {
        if let Some(Turn {
            reply: Reply::Thinking(t),
            ..
        }) = self.turns.last_mut()
        {
            *t = partial.to_string();
        }
    }

    pub fn answer(&mut self, text: &str, sources: Vec<SourceLine>) {
        if let Some(t) = self.turns.last_mut()
            && matches!(t.reply, Reply::Thinking(_))
        {
            t.reply = Reply::Answer {
                text: text.trim().to_string(),
                sources,
            };
        }
    }

    pub fn fail(&mut self, error: &str) {
        if let Some(t) = self.turns.last_mut()
            && matches!(t.reply, Reply::Thinking(_))
        {
            t.reply = Reply::Error(error.to_string());
        }
    }

    /// A question answered at once, without the model.
    pub fn say(&mut self, asked: &str, text: &str) {
        self.ask(asked);
        self.answer(text, vec![]);
    }

    pub fn clear(&mut self) {
        self.turns.clear();
    }

    /// The conversation as the panel lays it out, in order.
    pub fn blocks(&self) -> Vec<Block> {
        let mut out = vec![];
        for t in &self.turns {
            out.push(Block::Question(t.asked.clone()));
            out.push(match &t.reply {
                Reply::Thinking(p) => Block::Thinking(p.clone()),
                Reply::Answer { text, sources } => Block::Answer {
                    text: text.clone(),
                    sources: sources.clone(),
                },
                Reply::Error(e) => Block::Error(e.clone()),
            });
        }
        out
    }

    /// The conversation as plain text (VoiceOver's summary and the tests).
    pub fn transcript(&self) -> String {
        let mut s = String::new();
        for b in self.blocks() {
            match b {
                Block::Question(q) => s.push_str(&format!("You: {q}\n")),
                Block::Thinking(p) if p.is_empty() => s.push_str("Assistant: thinking\u{2026}\n"),
                Block::Thinking(p) => s.push_str(&format!("Assistant: {p}\n")),
                Block::Answer { text, sources } => {
                    s.push_str(&format!("Assistant: {text}\n"));
                    for l in sources {
                        s.push_str(&format!("  {}\n", l.label));
                    }
                }
                Block::Error(e) => s.push_str(&format!("Assistant couldn\u{2019}t answer: {e}\n")),
            }
        }
        s
    }
}

/// One piece of the conversation as the panel shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// The person's message: a bubble on the right.
    Question(String),
    /// A reply still arriving (empty before its first words).
    Thinking(String),
    Answer {
        text: String,
        sources: Vec<SourceLine>,
    },
    Error(String),
}

/// A page the answer came from: "[2] Title (host)", what it said when there is no model, and
/// the link that opens it at the passage.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceLine {
    pub label: String,
    pub detail: Option<String>,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn src(title: &str, text: &str) -> Source {
        Source {
            title: title.into(),
            url: format!("https://example.test/{}", title.to_lowercase()),
            open_url: format!("https://example.test/{}#:~:text=x", title.to_lowercase()),
            text: text.into(),
        }
    }

    #[test]
    fn typed_messages_reach_the_right_job() {
        use Intent::*;
        assert_eq!(intent("organize my tabs"), Organize(String::new()));
        assert_eq!(
            intent("Organise tabs by project."),
            Organize("Organise tabs by project.".into())
        );
        assert_eq!(
            intent("close the cooking tabs"),
            Organize("close the cooking tabs".into())
        );
        assert_eq!(intent("clean up my tabs please"), Organize(String::new()));
        assert_eq!(intent("organize my bookmarks"), OrganizeBookmarks(String::new()));
        assert_eq!(
            intent("sort bookmarks by school and games"),
            OrganizeBookmarks("sort bookmarks by school and games".into())
        );
        assert_eq!(intent("can you sort my tabs"), Organize(String::new()));
        assert_eq!(intent("bro whats up"), Greeting);
        assert_eq!(intent("Hey, how are you?"), Greeting);
        assert_eq!(intent("what can you do"), Greeting);
        assert_eq!(intent("summarize this page"), OutOfScope);
        assert_eq!(intent("write me a poem about cats"), OutOfScope);
        assert_eq!(intent("can you translate hello to french"), OutOfScope);
        assert_eq!(intent("what did I read about pfas enzymes"), Recall);
        assert_eq!(intent("that article about sleep last week"), Recall);
        assert_eq!(intent("what is the capital of france"), Recall);
    }

    #[test]
    fn a_turn_thinks_streams_then_answers_or_fails() {
        let mut c = Chat::default();
        assert!(c.blocks().is_empty() && !c.busy());
        c.ask(" Where was the PFAS enzyme? ");
        assert!(c.busy());
        assert_eq!(
            c.blocks(),
            vec![
                Block::Question("Where was the PFAS enzyme?".into()),
                Block::Thinking(String::new())
            ]
        );
        c.update("In soil");
        c.update("In soil bacteria [1].");
        assert_eq!(c.blocks()[1], Block::Thinking("In soil bacteria [1].".into()));
        let line = SourceLine {
            label: "[1] PFAS".into(),
            detail: None,
            open_url: "https://example.test".into(),
        };
        c.answer("In soil bacteria [1].", vec![line.clone()]);
        assert!(!c.busy());
        assert_eq!(
            c.blocks()[1],
            Block::Answer {
                text: "In soil bacteria [1].".into(),
                sources: vec![line]
            }
        );
        c.ask("And in water?");
        c.fail("Stopped.");
        assert_eq!(c.blocks()[3], Block::Error("Stopped.".into()));
        // A finished turn is never changed by a late reply.
        c.answer("late", vec![]);
        assert_eq!(c.blocks()[3], Block::Error("Stopped.".into()));
        c.say("hi", GREETING);
        assert!(c.transcript().contains("You: hi\nAssistant: Hi!"));
        c.clear();
        assert!(c.blocks().is_empty());
    }

    #[test]
    fn recall_sends_few_short_passages_and_links_cited_ones() {
        let many: Vec<Source> = (1..=6).map(|i| src(&format!("P{i}"), &"word ".repeat(400))).collect();
        let (prompt, kept) = recall_prompt("what about words", many);
        assert_eq!(kept.len(), RECALL_SOURCES);
        assert!(kept.iter().all(|s| s.text.chars().count() <= RECALL_CHARS));
        assert!(prompt.starts_with("what about words"));
        assert!(prompt.contains("[4] P4"));
        let cited = cited_sources("It was in soil [2], see also [9].", &kept);
        assert_eq!(cited.len(), 1);
        assert!(cited[0].label.starts_with("[2] P2"));
        // No number in the answer: the passages sharing its words, unnumbered.
        let read = vec![
            src("Headphones", "Our pick is the Soundcore Space Q45 at $99, with long battery."),
            src("Bread", "Feed your starter twice a day."),
        ];
        let cited = cited_sources("You read about the Soundcore Space Q45; they cost $99.", &read);
        assert_eq!(cited.len(), 1);
        assert!(cited[0].label.starts_with("Headphones"));
        assert!(cited_sources("Something else entirely.", &read).is_empty());
        let found = found_sources(&kept[..1]);
        assert!(found[0].detail.as_ref().unwrap().ends_with('\u{2026}'));
        assert!(!found[0].label.starts_with('['));
    }

    #[test]
    fn no_answer_is_recognised_in_any_quote_style() {
        assert!(is_no_answer("I couldn't find that in what you've read."));
        assert!(is_no_answer("I couldn\u{2019}t find that in what you\u{2019}ve read"));
        assert!(is_no_answer("  "));
        assert!(!is_no_answer("It was in soil bacteria [1]."));
    }

    #[test]
    fn statuses_and_failures_read_as_plain_words() {
        assert_eq!(status_line(Status::Available), "Apple Intelligence, on this Mac");
        assert!(status_line(Status::NotBuilt).contains("without Apple Intelligence"));
        assert!(by_site_note(Status::NotEnabled).contains("Apple Intelligence on"));
        assert_eq!(failure_text(&Failure::Cancelled), "Stopped.");
        assert!(failure_text(&Failure::TooLong).contains("fewer tabs"));
        assert!(failure_text(&Failure::Other("x".into())).ends_with(": x"));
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
}
