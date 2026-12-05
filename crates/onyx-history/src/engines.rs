//! Built-in search engines (Nook's `SearchProvider`) plus user-defined ones.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};

/// Everything except unreserved characters is encoded, so `&`, `#` and `+` in a query stay data.
const QUERY: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Percent-encodes `query` into `template`. Accepts `{query}`, Nook's `%@` and `%s`. Plain text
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
        .replace("%s", &encoded)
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
    Startpage,
}

impl SearchEngine {
    pub const ALL: [SearchEngine; 10] = [
        Self::Google,
        Self::DuckDuckGo,
        Self::Bing,
        Self::Brave,
        Self::Yahoo,
        Self::Perplexity,
        Self::Unduck,
        Self::Ecosia,
        Self::Kagi,
        Self::Startpage,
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
            Self::Startpage => "startpage",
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
            Self::Startpage => "Startpage",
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
            Self::Startpage => "https://www.startpage.com/do/search?q={query}",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.id() == id)
    }
}

/// A search engine the user added in Settings: `search.custom_engines` is a list of these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserEngine {
    /// Stable across edits of the name and keyword, so the engine chosen as the default stays
    /// chosen. Empty for an entry saved without one: the keyword stands in.
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub keyword: String,
    /// The address, with `%s` where the search goes.
    pub url: String,
}

impl UserEngine {
    /// Why this engine cannot be used, in a sentence for the user; `Ok` if it can.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.name.trim().is_empty() {
            return Err("Give the search engine a name.");
        }
        let k = self.keyword.trim();
        if k.is_empty() || k.contains(char::is_whitespace) {
            return Err("A keyword is one word, such as w for Wikipedia.");
        }
        if !self.url.contains("%s") {
            return Err("The address needs %s where the search goes.");
        }
        match url::Url::parse(&self.url.replace("%s", "x")) {
            Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => Ok(()),
            _ => Err("The address must be a web address, starting with http:// or https://."),
        }
    }

    /// Every engine of a saved list that parses, bad ones included, in order.
    pub fn parse_all(v: &serde_json::Value) -> Vec<UserEngine> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| serde_json::from_value(e.clone()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// For each engine, what is wrong with it ("" if nothing): its own problem, or a keyword or
    /// name an earlier engine already uses, or a name a built-in engine has (compared without case).
    pub fn problems(list: &[UserEngine]) -> Vec<&'static str> {
        list.iter()
            .enumerate()
            .map(|(i, e)| {
                if let Err(why) = e.check() {
                    return why;
                }
                let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
                // A popup titled with both names would be ambiguous, and so would the picker.
                if SearchEngine::ALL.iter().any(|b| same(b.name(), &e.name)) {
                    return "A built-in search engine already has this name.";
                }
                let earlier = &list[..i];
                if earlier
                    .iter()
                    .any(|o| o.check().is_ok() && same(&o.keyword, &e.keyword))
                {
                    "Another search engine already uses this keyword."
                } else if earlier
                    .iter()
                    .any(|o| o.check().is_ok() && same(&o.name, &e.name))
                {
                    "Another search engine already has this name."
                } else {
                    ""
                }
            })
            .collect()
    }

    /// The usable engines of a saved list, in order; bad and duplicate entries are skipped. An
    /// engine saved before built-in names were reserved keeps working under "<name> (custom)"
    /// (its id, and so a default chosen from it, is unchanged) instead of vanishing.
    pub fn parse_list(v: &serde_json::Value) -> Vec<UserEngine> {
        let mut all = Self::parse_all(v);
        for e in &mut all {
            if SearchEngine::ALL
                .iter()
                .any(|b| b.name().eq_ignore_ascii_case(e.name.trim()))
            {
                if e.id.trim().is_empty() {
                    e.id = e.keyword.trim().to_owned();
                }
                e.name = format!("{} (custom)", e.name.trim());
            }
        }
        let problems = Self::problems(&all);
        all.into_iter()
            .zip(problems)
            .filter(|(_, p)| p.is_empty())
            .map(|(e, _)| e)
            .collect()
    }

    /// The id the default-engine setting stores for this engine: `custom:<id>`.
    pub fn setting_id(&self) -> String {
        let id = if self.id.trim().is_empty() {
            self.keyword.trim()
        } else {
            self.id.trim()
        };
        format!("custom:{id}")
    }

    /// As a site search: typing the keyword, then Tab or a space, searches this engine.
    pub fn site_entry(&self) -> crate::site_search::SiteSearchEntry {
        let host = url::Url::parse(&self.url.replace("%s", "x"))
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        crate::site_search::SiteSearchEntry::new(
            self.name.trim(),
            &host,
            &self.url.replace("%s", "{query}"),
            "#2A9D8F",
            &[self.keyword.trim()],
        )
    }

    /// As an entry of an [`EngineList`], found by `custom:<keyword>`.
    pub fn custom(&self) -> CustomEngine {
        CustomEngine {
            id: self.setting_id(),
            name: self.name.trim().to_string(),
            template: self.url.replace("%s", "{query}"),
        }
    }
}

/// The engines and site searches the command bar uses: the built-ins plus `user`'s engines,
/// whose keywords come first so one overrides a built-in with the same keyword.
pub fn search_sets(user: &[UserEngine]) -> (EngineList, crate::site_search::SiteSearchRegistry) {
    let mut sites = crate::site_search::SiteSearchRegistry::with_defaults();
    let mut entries: Vec<_> = user.iter().map(UserEngine::site_entry).collect();
    entries.append(&mut sites.entries);
    sites.entries = entries;
    let engines = EngineList {
        custom: user.iter().map(UserEngine::custom).collect(),
    };
    (engines, sites)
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

    /// The one builder for a typed search: engine `id`'s URL for `query`, or Google's when the
    /// id is unknown (an engine removed since it was chosen). Encoding is `fill_template`'s, so a
    /// query in a path and a query in a parameter both come out right.
    pub fn search_url_or_google(&self, id: &str, query: &str) -> String {
        self.search_url(id, query)
            .unwrap_or_else(|| fill_template(SearchEngine::Google.template(), query))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_builtins_in_nook_order_then_startpage() {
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
                "kagi",
                "startpage"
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

    fn user(name: &str, keyword: &str, url: &str) -> UserEngine {
        UserEngine {
            id: String::new(),
            name: name.into(),
            keyword: keyword.into(),
            url: url.into(),
        }
    }

    #[test]
    fn user_engines_are_checked_and_bad_ones_skipped() {
        let ok = user(
            "Wikipedia",
            "w",
            "https://en.wikipedia.org/w/index.php?search=%s",
        );
        assert_eq!(ok.check(), Ok(()));
        assert!(user("", "w", &ok.url).check().is_err());
        assert!(user("W", "two words", &ok.url).check().is_err());
        assert!(user("W", "w", "https://x.test/").check().is_err());
        assert!(user("W", "w", "javascript:%s").check().is_err());
        let v = serde_json::json!([ok, {"name": "x"}, {"name": "B", "keyword": "b", "url": "no"}]);
        assert_eq!(UserEngine::parse_list(&v), vec![ok]);
        assert!(UserEngine::parse_list(&serde_json::json!("nope")).is_empty());
    }

    #[test]
    fn duplicate_keywords_and_names_are_rejected_and_the_id_survives_edits() {
        let a = user("Wiki", "w", "https://a.test/?q=%s");
        let dup_kw = user("Other", " W ", "https://b.test/?q=%s");
        let dup_name = user("wiki", "x", "https://c.test/?q=%s");
        let ok = user("Docs", "d", "https://d.test/?q=%s");
        let list = vec![a.clone(), dup_kw, dup_name, ok.clone()];
        assert_eq!(
            UserEngine::problems(&list),
            [
                "",
                "Another search engine already uses this keyword.",
                "Another search engine already has this name.",
                ""
            ]
        );
        let json = serde_json::to_value(&list).unwrap();
        assert_eq!(UserEngine::parse_list(&json), vec![a.clone(), ok]);
        // The default is stored by id, so renaming the keyword keeps it pointing at the engine.
        let mut with_id = a;
        with_id.id = "k3j2".into();
        let before = with_id.setting_id();
        with_id.keyword = "wp".into();
        assert_eq!(before, "custom:k3j2");
        assert_eq!(with_id.setting_id(), before);
        assert_eq!(
            user("N", "kw", "https://x.test/%s").setting_id(),
            "custom:kw"
        );
    }

    #[test]
    fn user_engine_becomes_a_site_search_and_a_custom_engine() {
        let e = user("Wikipedia", " w ", "https://en.wikipedia.org/?search=%s");
        let site = e.site_entry();
        assert!(site.matches("w"));
        assert_eq!(
            site.search_url("rust lang").unwrap(),
            "https://en.wikipedia.org/?search=rust%20lang"
        );
        let list = EngineList {
            custom: vec![e.custom()],
        };
        assert_eq!(
            list.search_url("custom:w", "a b").unwrap(),
            "https://en.wikipedia.org/?search=a%20b"
        );
        assert_eq!(
            fill_template("https://x.test/?q=%s", "a b"),
            "https://x.test/?q=a%20b"
        );
    }

    #[test]
    fn user_keywords_come_before_the_built_in_site_searches() {
        let yt = user("My video site", "yt", "https://v.test/?q=%s");
        let (engines, sites) = search_sets(std::slice::from_ref(&yt));
        assert_eq!(sites.entries[0].name, "My video site");
        assert!(sites.entries.len() > 1, "the defaults stay");
        assert_eq!(
            engines.search_url("custom:yt", "a").unwrap(),
            "https://v.test/?q=a"
        );
    }

    #[test]
    fn typed_search_url_is_one_builder_with_google_fallback() {
        let w = user("Wiki", "w", "https://w.test/search/%s");
        let (engines, _) = search_sets(std::slice::from_ref(&w));
        assert_eq!(
            engines.search_url_or_google("custom:w", "a b+c"),
            "https://w.test/search/a%20b%2Bc"
        );
        assert_eq!(
            engines.search_url_or_google("kagi", "a b"),
            "https://kagi.com/search?q=a%20b"
        );
        assert_eq!(
            engines.search_url_or_google("custom:gone", "x"),
            "https://www.google.com/search?q=x"
        );
    }

    #[test]
    fn startpage_is_a_builtin() {
        assert_eq!(
            SearchEngine::from_id("startpage").unwrap().template(),
            "https://www.startpage.com/do/search?q={query}"
        );
    }

    #[test]
    fn a_custom_name_may_not_match_a_builtin_name() {
        let mk = |name: &str, kw: &str| UserEngine {
            id: String::new(),
            name: name.into(),
            keyword: kw.into(),
            url: "https://e.test/?q=%s".into(),
        };
        let list = [mk("google", "g1"), mk(" BING ", "b1"), mk("Wiki", "w")];
        assert_eq!(
            UserEngine::problems(&list),
            [
                "A built-in search engine already has this name.",
                "A built-in search engine already has this name.",
                ""
            ]
        );
        // Saved lists keep such engines, renamed, with their ids.
        let kept = UserEngine::parse_list(&serde_json::to_value(&list).unwrap());
        let names: Vec<&str> = kept.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["google (custom)", "BING (custom)", "Wiki"]);
        assert_eq!(kept[0].setting_id(), "custom:g1");
    }

    #[test]
    fn unknown_engine_is_none() {
        assert!(EngineList::default().search_url("nope", "x").is_none());
    }
}
