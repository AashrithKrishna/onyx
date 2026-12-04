//! Site search (Tab-to-search). Ported from Nook's `SiteSearchEntry`, plus short keywords (`yt`, `gh`).

use crate::engines::fill_template;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteSearchEntry {
    pub name: String,
    pub domain: String,
    /// `{query}` placeholder.
    pub template: String,
    pub color_hex: String,
    #[serde(default)]
    pub keywords: Vec<String>,
}

impl SiteSearchEntry {
    pub fn new(
        name: &str,
        domain: &str,
        template: &str,
        color_hex: &str,
        keywords: &[&str],
    ) -> Self {
        Self {
            name: name.into(),
            domain: domain.into(),
            template: template.into(),
            color_hex: color_hex.into(),
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
        }
    }

    /// Nook's rule (name or domain starts with the text), plus keywords.
    pub fn matches(&self, prefix: &str) -> bool {
        let p = prefix.trim().to_lowercase();
        !p.is_empty()
            && (self.name.to_lowercase().starts_with(&p)
                || self.domain.to_lowercase().starts_with(&p)
                || self
                    .keywords
                    .iter()
                    .any(|k| k.to_lowercase().starts_with(&p)))
    }

    pub fn search_url(&self, query: &str) -> Option<String> {
        let t = if self.template.starts_with("http://") || self.template.starts_with("https://") {
            self.template.clone()
        } else {
            format!("https://{}", self.template)
        };
        url::Url::parse(&fill_template(&t, query))
            .ok()
            .map(|u| u.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteSearchRegistry {
    pub entries: Vec<SiteSearchEntry>,
}

impl SiteSearchRegistry {
    /// Nook's default list, in its order.
    pub fn with_defaults() -> Self {
        let e = SiteSearchEntry::new;
        Self {
            entries: vec![
                e(
                    "YouTube",
                    "youtube.com",
                    "https://www.youtube.com/results?search_query={query}",
                    "#E62617",
                    &["yt"],
                ),
                e(
                    "GitHub",
                    "github.com",
                    "https://github.com/search?q={query}",
                    "#8B4DD9",
                    &["gh"],
                ),
                e(
                    "Reddit",
                    "reddit.com",
                    "https://www.reddit.com/search/?q={query}",
                    "#FF7300",
                    &["r"],
                ),
                e(
                    "X",
                    "x.com",
                    "https://x.com/search?q={query}",
                    "#666666",
                    &["twitter"],
                ),
                e(
                    "Wikipedia",
                    "wikipedia.org",
                    "https://en.wikipedia.org/w/index.php?search={query}",
                    "#737373",
                    &["wiki"],
                ),
                e(
                    "Amazon",
                    "amazon.com",
                    "https://www.amazon.com/s?k={query}",
                    "#FF8C00",
                    &["amz"],
                ),
                e(
                    "Twitch",
                    "twitch.tv",
                    "https://www.twitch.tv/search?term={query}",
                    "#9146EB",
                    &[],
                ),
                e(
                    "Spotify",
                    "open.spotify.com",
                    "https://open.spotify.com/search/{query}",
                    "#1DB954",
                    &[],
                ),
                e(
                    "Stack Overflow",
                    "stackoverflow.com",
                    "https://stackoverflow.com/search?q={query}",
                    "#F28C0D",
                    &["so"],
                ),
                e(
                    "Perplexity",
                    "perplexity.ai",
                    "https://www.perplexity.ai/search?q={query}",
                    "#20B8CD",
                    &["pplx"],
                ),
                e(
                    "ChatGPT",
                    "chatgpt.com",
                    "https://chatgpt.com/?q={query}",
                    "#10A37F",
                    &["gpt"],
                ),
                e(
                    "Claude",
                    "claude.ai",
                    "https://claude.ai/new?q={query}",
                    "#D97757",
                    &[],
                ),
                e(
                    "Gemini",
                    "gemini.google.com",
                    "https://gemini.google.com/app?q={query}",
                    "#8E75B2",
                    &[],
                ),
                e(
                    "Grok",
                    "grok.com",
                    "https://grok.com/?q={query}",
                    "#000000",
                    &[],
                ),
            ],
        }
    }

    /// First entry whose name, domain or keyword starts with the typed text.
    pub fn matching(&self, typed: &str) -> Option<&SiteSearchEntry> {
        self.entries.iter().find(|s| s.matches(typed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_nook_list() {
        let r = SiteSearchRegistry::with_defaults();
        assert_eq!(r.entries.len(), 14);
        assert_eq!(r.entries[0].name, "YouTube");
        assert_eq!(r.entries[13].name, "Grok");
    }

    #[test]
    fn matches_name_domain_and_keyword_prefix() {
        let r = SiteSearchRegistry::with_defaults();
        for t in ["yt", "you", "youtube.c", "YouT"] {
            assert_eq!(r.matching(t).unwrap().name, "YouTube", "{t}");
        }
        assert_eq!(r.matching("so").unwrap().name, "Stack Overflow");
        assert_eq!(r.matching("gh").unwrap().name, "GitHub");
    }

    #[test]
    fn search_url_encodes_query() {
        let r = SiteSearchRegistry::with_defaults();
        assert_eq!(
            r.matching("yt").unwrap().search_url("rust & go").unwrap(),
            "https://www.youtube.com/results?search_query=rust%20%26%20go"
        );
        let bare = SiteSearchEntry::new("B", "b.test", "b.test/s?q={query}", "#000000", &[]);
        assert_eq!(bare.search_url("a b").unwrap(), "https://b.test/s?q=a%20b");
    }

    #[test]
    fn empty_text_never_matches() {
        let r = SiteSearchRegistry::with_defaults();
        assert!(r.matching("").is_none());
        assert!(r.matching("   ").is_none());
        assert!(r.matching("zzzz").is_none());
    }
}
