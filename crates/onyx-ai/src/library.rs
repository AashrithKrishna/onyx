//! Answers from what the user read: the passages a question found in their reading memory go
//! to the model as numbered sources, and the reply cites them as `[1]`, `[2]`.

/// Characters of one source sent to the model.
pub const SOURCE_CHARS: usize = 1500;
/// Characters of all sources together.
pub const SOURCES_CHARS: usize = 12_000;
/// Sources sent with one question.
pub const MAX_SOURCES: usize = 8;

/// A passage the user read, as found for a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub title: String,
    pub url: String,
    /// Where opening it goes: the page scrolled to the passage, or the page.
    pub open_url: String,
    pub text: String,
}

impl Source {
    /// "Title (host)", for menus and the transcript.
    pub fn label(&self) -> String {
        let host = url::Url::parse(&self.url)
            .ok()
            .and_then(|u| {
                u.host_str()
                    .map(|h| h.trim_start_matches("www.").to_owned())
            })
            .unwrap_or_default();
        let title = if self.title.trim().is_empty() {
            host.clone()
        } else {
            self.title.trim().to_owned()
        };
        if host.is_empty() || title == host {
            title
        } else {
            format!("{title} ({host})")
        }
    }
}

/// What the system prompt adds when the user's reading may be attached.
pub const LIBRARY_RULES: &str = "Sometimes the person's message ends with passages they read \
earlier in this browser, numbered [1], [2] and so on. They were found by matching words, so \
some may be unrelated: use only the ones that actually answer the question and ignore the rest \
without mentioning them. Cite each claim taken from a passage with its number, like [2]. Never \
combine passages into claims they don't make. If none of them answer the question, answer \
from what you know, without citing.";

fn cut(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// The question with the sources appended, numbered from 1. At most `MAX_SOURCES`, each cut to
/// `SOURCE_CHARS` and all together to `SOURCES_CHARS`; returns how many were included, so the
/// citation numbers match `sources[..n]`. With no sources the question goes alone.
pub fn question_with_sources(question: &str, sources: &[Source]) -> (String, usize) {
    if sources.is_empty() {
        return (question.to_owned(), 0);
    }
    let mut out = format!("{question}\n\nPassages I read earlier:\n");
    let mut used = 0;
    let mut n = 0;
    for s in sources.iter().take(MAX_SOURCES) {
        let left = SOURCES_CHARS.saturating_sub(used);
        if left < 200 {
            break;
        }
        let text = cut(s.text.trim(), SOURCE_CHARS.min(left));
        used += text.chars().count();
        n += 1;
        out.push_str(&format!(
            "\n[{n}] {} \u{2014} {}\n{text}\n",
            s.title.trim(),
            s.url
        ));
    }
    (out, n)
}

/// The source numbers a reply cites (`[2]`, `[1, 3]`, `[1][2]`), each once, in first-cited
/// order, only those from 1 to `count`.
pub fn cited(reply: &str, count: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut rest = reply;
    while let Some(open) = rest.find('[') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find(']') else { break };
        let inside = &rest[..close];
        if inside
            .chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == ' ')
        {
            for part in inside.split(',') {
                if let Ok(k) = part.trim().parse::<usize>()
                    && (1..=count).contains(&k)
                    && !out.contains(&k)
                {
                    out.push(k);
                }
            }
        }
        rest = &rest[close + 1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(i: usize, text: &str) -> Source {
        Source {
            title: format!("Page {i}"),
            url: format!("https://www.site{i}.test/a"),
            open_url: format!("https://www.site{i}.test/a#:~:text=x"),
            text: text.into(),
        }
    }

    #[test]
    fn no_sources_sends_the_question_alone() {
        assert_eq!(question_with_sources("why?", &[]), ("why?".into(), 0));
    }

    #[test]
    fn sources_are_numbered_with_title_and_address() {
        let (q, n) = question_with_sources(
            "what breaks the bond?",
            &[src(1, "An enzyme."), src(2, "Heat.")],
        );
        assert_eq!(n, 2);
        assert!(q.starts_with("what breaks the bond?\n\nPassages I read earlier:\n"));
        assert!(q.contains("[1] Page 1 \u{2014} https://www.site1.test/a\nAn enzyme."));
        assert!(q.contains("[2] Page 2 \u{2014} https://www.site2.test/a\nHeat."));
    }

    #[test]
    fn sources_are_capped_each_and_together() {
        let long = "é".repeat(5000);
        let many: Vec<Source> = (1..=20).map(|i| src(i, &long)).collect();
        let (q, n) = question_with_sources("q", &many);
        assert_eq!(n, SOURCES_CHARS / SOURCE_CHARS);
        assert!(q.matches('é').count() <= SOURCES_CHARS);
        let (_, n) =
            question_with_sources("q", &(1..=20).map(|i| src(i, "short")).collect::<Vec<_>>());
        assert_eq!(n, MAX_SOURCES);
    }

    #[test]
    fn citations_found_once_in_order_and_in_range() {
        assert_eq!(
            cited(
                "It is an enzyme [2], made in 2024 [1, 2][3]. See [9] and [x].",
                3
            ),
            [2, 1, 3]
        );
        assert!(cited("no citations, just [brackets] and [ ]", 3).is_empty());
        assert!(cited("unclosed [1", 3).is_empty());
    }

    #[test]
    fn labels() {
        assert_eq!(src(1, "").label(), "Page 1 (site1.test)");
        let mut s = src(1, "");
        s.title = " ".into();
        assert_eq!(s.label(), "site1.test");
    }
}
