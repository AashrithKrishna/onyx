//! Built-in search engines (Nook's `SearchProvider`) plus user-defined ones.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};

/// Everything except unreserved characters is encoded, so `&`, `#` and `+` in a query stay data.
const QUERY: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Percent-encodes `query` into `template`. Accepts `{query}` and Nook's `%@`. Plain text
/// replacement, so a stray `%d` in a user template is left alone.
pub fn fill_template(template: &str, query: &str) -> String {
    let mut encoded = utf8_percent_encode(query, QUERY).to_string();
    // A dot-only value in a path template (`/search/..`) would be normalised away by URL parsing.
    if encoded.chars().all(|c| c == '.') {
        encoded = encoded.replace('.', "%2E");
    }
    template
        .replace("{query}", &encoded)
        .replace("%@", &encoded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchEngine {
    Google,
    DuckDuckGo,
    Bing,
    Brave,
    Yahoo,
    Perplexity,
    Unduck,
    Ecosia,
    Kagi,
}

impl SearchEngine {
    pub const ALL: [SearchEngine; 9] = [
        Self::Google,
        Self::DuckDuckGo,
        Self::Bing,
        Self::Brave,
        Self::Yahoo,
        Self::Perplexity,
        Self::Unduck,
        Self::Ecosia,
        Self::Kagi,
    ];

    /// Same raw values as Nook's `SearchProvider`, so a settings value carries over.
    pub fn id(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::DuckDuckGo => "duckDuckGo",
            Self::Bing => "bing",
            Self::Brave => "brave",
            Self::Yahoo => "yahoo",
            Self::Perplexity => "perplexity",
            Self::Unduck => "unduck",
            Self::Ecosia => "ecosia",
            Self::Kagi => "kagi",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Bing => "Bing",
            Self::Brave => "Brave",
            Self::Yahoo => "Yahoo",
            Self::Perplexity => "Perplexity",
            Self::Unduck => "Unduck",
            Self::Ecosia => "Ecosia",
            Self::Kagi => "Kagi",
        }
    }

    pub fn template(self) -> &'static str {
        match self {
            Self::Google => "https://www.google.com/search?q={query}",
            Self::DuckDuckGo => "https://duckduckgo.com/?q={query}",
            Self::Bing => "https://www.bing.com/search?q={query}",
            Self::Brave => "https://search.brave.com/search?q={query}",
            Self::Yahoo => "https://search.yahoo.com/search?p={query}",
            Self::Perplexity => "https://www.perplexity.ai/search?q={query}",
            Self::Unduck => "https://unduck.link?q={query}",
            Self::Ecosia => "https://www.ecosia.org/search?q={query}",
            Self::Kagi => "https://kagi.com/search?q={query}",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.id() == id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomEngine {
    pub id: String,
    pub name: String,
    pub template: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineList {
    pub custom: Vec<CustomEngine>,
}

impl EngineList {
    /// Built-ins first, then custom engines. Unknown ids resolve to nothing; the caller picks the default.
    pub fn template(&self, id: &str) -> Option<String> {
        SearchEngine::from_id(id)
            .map(|e| e.template().to_string())
            .or_else(|| {
                self.custom
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.template.clone())
            })
    }

    pub fn search_url(&self, id: &str, query: &str) -> Option<String> {
        self.template(id).map(|t| fill_template(&t, query))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_builtins_in_nook_order() {
        let ids: Vec<_> = SearchEngine::ALL.iter().map(|e| e.id()).collect();
        assert_eq!(
            ids,
            [
                "google",
                "duckDuckGo",
                "bing",
                "brave",
                "yahoo",
                "perplexity",
                "unduck",
                "ecosia",
                "kagi"
            ]
        );
        assert!(
            SearchEngine::ALL
                .iter()
                .all(|e| e.template().contains("{query}"))
        );
        assert_eq!(
            SearchEngine::Yahoo.template(),
            "https://search.yahoo.com/search?p={query}"
        );
    }

    #[test]
    fn fill_template_encodes_space_and_ampersand() {
        assert_eq!(
            fill_template("https://x.test/?q={query}", "a b&c#d+e"),
            "https://x.test/?q=a%20b%26c%23d%2Be"
        );
        assert_eq!(
            fill_template("https://x.test/?q=%@", "a b"),
            "https://x.test/?q=a%20b"
        );
    }

    #[test]
    fn dot_only_query_cannot_escape_path() {
        assert_eq!(
            fill_template("https://s.test/search/{query}", ".."),
            "https://s.test/search/%2E%2E"
        );
        assert_eq!(
            fill_template("https://s.test/?q={query}", "a.b"),
            "https://s.test/?q=a.b"
        );
    }

    #[test]
    fn fill_template_ignores_percent_d_in_template() {
        assert_eq!(
            fill_template("https://x.test/%d%n?q={query}", "hi"),
            "https://x.test/%d%n?q=hi"
        );
    }

    #[test]
    fn custom_engine_resolves_by_id() {
        let list = EngineList {
            custom: vec![CustomEngine {
                id: "c1".into(),
                name: "Mine".into(),
                template: "https://m.test/s?q=%@".into(),
            }],
        };
        assert_eq!(
            list.search_url("c1", "rust lang").unwrap(),
            "https://m.test/s?q=rust%20lang"
        );
        assert_eq!(
            list.search_url("kagi", "x").unwrap(),
            "https://kagi.com/search?q=x"
        );
    }

    #[test]
    fn unknown_engine_is_none() {
        assert!(EngineList::default().search_url("nope", "x").is_none());
    }
}
