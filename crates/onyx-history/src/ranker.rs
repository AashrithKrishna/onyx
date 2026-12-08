//! Orders command-bar results from every source. Pure: no DB, no clock. Callers pass candidates
//! they already hold in memory, DB hits and the learner scores for the typed query.
//!
//! Ported from Nook's `SearchManager.compose` / `typedStartsTab` / `AutofillRanking`, with
//! Zen's learner scores folded into each result's score.

use crate::learner::LearnerScores;
use crate::site_search::SiteSearchEntry;
use crate::url_utils::{host_of, is_likely_url, typed_starts_tab};
use std::cmp::Ordering;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    OpenTab,
    Favourite,
    Pinned,
    Command,
    Setting,
    History,
    PageText,
    Suggestion,
}

/// A thing the bar can show. `id` must be stable across keystrokes and launches (`tab:<uuid>`,
/// `cmd:new-space`, `hist:<url>`), because the learner keys on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub source: Source,
    pub title: String,
    pub url: Option<String>,
    pub visit_count: u32,
    /// Unix seconds: last visit for history, last use for tabs. 0 when unknown.
    pub last_visit: i64,
}

impl Candidate {
    pub fn new(id: &str, source: Source, title: &str, url: Option<&str>) -> Self {
        Self {
            id: id.into(),
            source,
            title: title.into(),
            url: url.map(Into::into),
            visit_count: 0,
            last_visit: 0,
        }
    }

    pub fn suggestion(text: &str) -> Self {
        Self::new(&format!("sugg:{text}"), Source::Suggestion, text, None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKind {
    OpenTabs,
    Saved,
    Commands,
    Settings,
    History,
    PageText,
    Suggestions,
    /// "keyword text": search that site, after the plain search.
    SiteSearch,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
    pub candidate: Candidate,
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub kind: GroupKind,
    pub results: Vec<Ranked>,
}

/// The row Return acts on.
#[derive(Clone, Debug, PartialEq)]
pub enum TopRow {
    /// Inline completion to this bare host.
    Autofill(String),
    /// An open tab that starts with what was typed (Return switches to it), or the best history
    /// page by frecency and match (Return opens it).
    Tab(Candidate),
    Url(String),
    Search(String),
    /// Tab-to-search is active: Return searches this site.
    SiteSearch {
        name: String,
        url: String,
    },
}

#[derive(Clone, Debug, Default)]
pub enum SiteSearchState<'a> {
    #[default]
    Off,
    /// The typed text matches a site: show a "Tab to search" hint.
    Hint(&'a SiteSearchEntry),
    /// The user pressed Tab: the typed text is now the site's query.
    Active(&'a SiteSearchEntry),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ranking {
    pub top: Option<TopRow>,
    pub groups: Vec<Group>,
    /// Name of the site to offer Tab-to-search for.
    pub tab_to_search: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub tabs: usize,
    pub saved: usize,
    pub commands: usize,
    pub settings: usize,
    pub history: usize,
    pub page_text: usize,
    pub suggestions: usize,
    /// Tabs shown for an empty query.
    pub empty_tabs: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            tabs: 3,
            saved: 3,
            commands: 5,
            settings: 3,
            history: 3,
            page_text: 3,
            suggestions: 5,
            empty_tabs: 5,
        }
    }
}

pub struct RankInput<'a> {
    pub query: &'a str,
    pub candidates: &'a [Candidate],
    pub autofill_host: Option<&'a str>,
    pub learner: &'a LearnerScores,
    pub site_search: SiteSearchState<'a>,
    /// Unix seconds.
    pub now: i64,
}

#[derive(Default)]
pub struct Ranker {
    pub limits: Limits,
}

const LEARNER_WEIGHT: f64 = 1.5;
const DAY: f64 = 86_400.0;
/// A top hit whose host starts with the typed text beats one that only matches a title.
const HOST_BONUS: f64 = 1.5;
/// The least score (match + frecency + bonus) a page needs to lead over the typed search.
const HIT_MIN: f64 = 3.5;

/// Scheme-, `www.`- and trailing-slash-insensitive key for de-duplicating URLs across groups.
fn url_key(u: &str) -> String {
    let rest = u.split_once("://").map_or(u, |(_, r)| r);
    let (host, tail) = rest
        .find(['/', '?', '#'])
        .map_or((rest, ""), |i| rest.split_at(i));
    let host = host.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    format!("{host}{}", tail.trim_end_matches('/'))
}

/// 3 = a word starts the title or host, 2 = starts a word in the title, 1 = substring. None unless
/// every word appears in the title or URL.
fn match_quality(words: &[String], c: &Candidate) -> Option<f64> {
    let title = c.title.to_lowercase();
    let url = c.url.as_deref().map(str::to_lowercase).unwrap_or_default();
    let host = c.url.as_deref().and_then(host_of).unwrap_or_default();
    let mut total = 0.0;
    for w in words {
        let q = if title.starts_with(w.as_str()) || host.starts_with(w.as_str()) {
            3.0
        } else if title
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|t| t.starts_with(w.as_str()))
        {
            2.0
        } else if title.contains(w.as_str()) || url.contains(w.as_str()) {
            1.0
        } else {
            return None;
        };
        total += q;
    }
    Some(total / words.len() as f64)
}

fn cmp_ranked(a: &Ranked, b: &Ranked) -> Ordering {
    b.score
        .total_cmp(&a.score)
        .then(b.candidate.last_visit.cmp(&a.candidate.last_visit))
        .then(a.candidate.source_rank().cmp(&b.candidate.source_rank()))
        .then(a.candidate.id.cmp(&b.candidate.id))
}

impl Candidate {
    fn source_rank(&self) -> u8 {
        self.source as u8
    }
}

impl Ranker {
    pub fn rank(&self, input: &RankInput) -> Ranking {
        let typed = input.query.trim();
        let l = &self.limits;
        if typed.is_empty() {
            let mut tabs: Vec<Ranked> = input
                .candidates
                .iter()
                .filter(|c| c.source == Source::OpenTab)
                .map(|c| Ranked {
                    candidate: c.clone(),
                    score: 0.0,
                })
                .collect();
            tabs.sort_by(cmp_ranked);
            tabs.truncate(l.empty_tabs);
            let groups = if tabs.is_empty() {
                vec![]
            } else {
                vec![Group {
                    kind: GroupKind::OpenTabs,
                    results: tabs,
                }]
            };
            return Ranking {
                top: None,
                groups,
                tab_to_search: None,
            };
        }

        if let SiteSearchState::Active(site) = &input.site_search {
            let top = site.search_url(typed).map(|url| TopRow::SiteSearch {
                name: site.name.clone(),
                url,
            });
            return Ranking {
                top,
                groups: vec![],
                tab_to_search: None,
            };
        }
        let tab_to_search = match &input.site_search {
            SiteSearchState::Hint(s) => Some(s.name.clone()),
            _ => None,
        };

        let lower = typed.to_lowercase();
        // Hosts carry no `www.`, so the typed text drops it, as `typed_starts_tab` does.
        let bare = lower.strip_prefix("www.").unwrap_or(&lower);
        let words: Vec<String> = bare.split_whitespace().map(str::to_string).collect();
        let now = input.now;

        let mut buckets: [Vec<Ranked>; 7] = Default::default();
        let mut text_rank = 0u32;
        for c in input.candidates {
            // FTS hits and server suggestions were already matched by their source. Page text
            // arrives in bm25 order, so earlier hits score a hair higher and keep that order.
            let quality = match c.source {
                Source::PageText => {
                    text_rank += 1;
                    Some(1.0 - f64::from(text_rank) * 1e-4)
                }
                Source::Suggestion => Some(1.0),
                _ => match_quality(&words, c),
            };
            let Some(q) = quality else { continue };
            let mut score = q + LEARNER_WEIGHT * input.learner.get(&c.id);
            if c.source == Source::History {
                let age_days = ((now - c.last_visit).max(0) as f64) / DAY;
                score += 0.3 * f64::from(c.visit_count).ln_1p() + 0.5 * 0.5f64.powf(age_days / 7.0);
            }
            let slot = match c.source {
                Source::OpenTab => 0,
                Source::Favourite | Source::Pinned => 1,
                Source::Command => 2,
                Source::Setting => 3,
                Source::History => 4,
                Source::PageText => 5,
                Source::Suggestion => 6,
            };
            buckets[slot].push(Ranked {
                candidate: c.clone(),
                score,
            });
        }
        for b in &mut buckets {
            b.sort_by(cmp_ranked);
        }

        // A tab the typed text starts leads, so Return switches to it.
        let mut seen: HashSet<String> = HashSet::new();
        let mut top = None;
        if let Some(i) = buckets[0].iter().position(|r| {
            r.candidate
                .url
                .as_deref()
                .is_some_and(|u| typed_starts_tab(typed, &r.candidate.title, u))
        }) {
            let r = buckets[0].remove(i);
            if let Some(u) = &r.candidate.url {
                seen.insert(url_key(u));
            }
            top = Some(TopRow::Tab(r.candidate));
        }
        let host = input
            .autofill_host
            .filter(|h| !bare.is_empty() && h.to_lowercase().starts_with(bare));
        if top.is_none() && host.is_none() && !is_likely_url(typed) {
            // The best open tab or history page: match quality plus frecency, host prefix first.
            let hit_score = |r: &Ranked| {
                let host = r
                    .candidate
                    .url
                    .as_deref()
                    .and_then(host_of)
                    .unwrap_or_default();
                let bonus = if words.iter().all(|w| host.starts_with(w.as_str())) {
                    HOST_BONUS
                } else {
                    0.0
                };
                r.score + bonus
            };
            let best = [0usize, 4]
                .into_iter()
                .flat_map(|b| buckets[b].iter().enumerate().map(move |(i, r)| (b, i, r)))
                .map(|(b, i, r)| (b, i, hit_score(r)))
                .filter(|(_, _, s)| *s >= HIT_MIN)
                .max_by(|a, b| a.2.total_cmp(&b.2));
            if let Some((b, i, _)) = best {
                let r = buckets[b].remove(i);
                if let Some(u) = &r.candidate.url {
                    seen.insert(url_key(u));
                }
                top = Some(TopRow::Tab(r.candidate));
            }
        }
        if top.is_none() {
            top = Some(match host {
                Some(h) => TopRow::Autofill(h.to_string()),
                None if is_likely_url(typed) => TopRow::Url(typed.to_string()),
                None => TopRow::Search(typed.to_string()),
            });
        }

        let caps = [
            l.tabs,
            l.saved,
            l.commands,
            l.settings,
            l.history,
            l.page_text,
            l.suggestions,
        ];
        let kinds = [
            GroupKind::OpenTabs,
            GroupKind::Saved,
            GroupKind::Commands,
            GroupKind::Settings,
            GroupKind::History,
            GroupKind::PageText,
            GroupKind::Suggestions,
        ];
        let mut groups = Vec::new();
        for (i, bucket) in buckets.into_iter().enumerate() {
            let mut results = Vec::new();
            for r in bucket {
                if results.len() >= caps[i] {
                    break;
                }
                if let Some(u) = &r.candidate.url
                    && !seen.insert(url_key(u))
                {
                    continue;
                }
                results.push(r);
            }
            if !results.is_empty() {
                groups.push(Group {
                    kind: kinds[i],
                    results,
                });
            }
        }
        Ranking {
            top,
            groups,
            tab_to_search,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::site_search::SiteSearchRegistry;

    fn tab(id: &str, title: &str, url: &str) -> Candidate {
        Candidate::new(id, Source::OpenTab, title, Some(url))
    }
    fn hist(url: &str, title: &str, visits: u32, last: i64) -> Candidate {
        Candidate {
            id: format!("hist:{url}"),
            source: Source::History,
            title: title.into(),
            url: Some(url.into()),
            visit_count: visits,
            last_visit: last,
        }
    }
    fn run(q: &str, cs: &[Candidate]) -> Ranking {
        run_with(q, cs, None, &LearnerScores::default())
    }
    fn run_with(q: &str, cs: &[Candidate], auto: Option<&str>, l: &LearnerScores) -> Ranking {
        Ranker::default().rank(&RankInput {
            query: q,
            candidates: cs,
            autofill_host: auto,
            learner: l,
            site_search: SiteSearchState::Off,
            now: 1_000_000,
        })
    }
    fn ids(g: &Group) -> Vec<&str> {
        g.results.iter().map(|r| r.candidate.id.as_str()).collect()
    }

    #[test]
    fn typed_prefix_tab_leads() {
        let r = run("goo", &[tab("t1", "Search", "https://www.google.test/")]);
        assert!(matches!(r.top, Some(TopRow::Tab(ref c)) if c.id == "t1"));
        assert!(r.groups.is_empty(), "the lead tab is not repeated");
    }

    #[test]
    fn autofill_row_when_host_prefixes_typed() {
        let r = run_with(
            "face",
            &[],
            Some("facebook.test"),
            &LearnerScores::default(),
        );
        assert_eq!(r.top, Some(TopRow::Autofill("facebook.test".into())));
        let r = run_with("zzz", &[], Some("facebook.test"), &LearnerScores::default());
        assert_eq!(
            r.top,
            Some(TopRow::Search("zzz".into())),
            "stale autofill is ignored"
        );
    }

    #[test]
    fn url_row_vs_search_row() {
        assert_eq!(
            run("example.test", &[]).top,
            Some(TopRow::Url("example.test".into()))
        );
        assert_eq!(
            run("rust book", &[]).top,
            Some(TopRow::Search("rust book".into()))
        );
    }

    #[test]
    fn all_words_required() {
        let cs = [
            tab("a", "Rust book", "https://a.test/"),
            tab("b", "Rust only", "https://b.test/"),
        ];
        let r = run("book rust", &cs);
        let all: Vec<_> = r.groups.iter().flat_map(ids).collect();
        assert_eq!(all, ["a"]);
    }

    #[test]
    fn history_dedupes_against_open_tab() {
        let cs = [
            tab("t", "Notes page", "https://notes.test/a"),
            hist("http://www.notes.test/a/", "Notes page", 3, 10),
        ];
        let r = run("page", &cs);
        assert_eq!(r.groups.len(), 1);
        assert_eq!(r.groups[0].kind, GroupKind::OpenTabs);
    }

    #[test]
    fn learned_result_outranks_equal_match() {
        let cs = [
            Candidate::new("cmd:a", Source::Command, "Open thing A", None),
            Candidate::new("cmd:b", Source::Command, "Open thing B", None),
        ];
        assert_eq!(ids(&run("open", &cs).groups[0]), ["cmd:a", "cmd:b"]);
        let mut l = LearnerScores::default();
        l.0.insert("cmd:b".into(), 3.0);
        assert_eq!(
            ids(&run_with("open", &cs, None, &l).groups[0]),
            ["cmd:b", "cmd:a"]
        );
    }

    #[test]
    fn learned_result_never_beats_top_row() {
        let mut l = LearnerScores::default();
        l.0.insert("cmd:z".into(), 5.0);
        let cs = [Candidate::new("cmd:z", Source::Command, "Zoom in", None)];
        let r = run_with("zoom", &cs, None, &l);
        assert_eq!(r.top, Some(TopRow::Search("zoom".into())));
        assert_eq!(ids(&r.groups[0]), ["cmd:z"]);
    }

    #[test]
    fn negative_learner_sinks_result() {
        let cs = [
            Candidate::new("cmd:a", Source::Command, "Open A", None),
            Candidate::new("cmd:b", Source::Command, "Open B", None),
        ];
        let mut l = LearnerScores::default();
        l.0.insert("cmd:a".into(), -2.0);
        assert_eq!(
            ids(&run_with("open", &cs, None, &l).groups[0]),
            ["cmd:b", "cmd:a"]
        );
    }

    #[test]
    fn group_order_and_caps() {
        let mut cs = Vec::new();
        for i in 0..6 {
            cs.push(tab(
                &format!("t{i}"),
                &format!("item {i}"),
                &format!("https://t{i}.test/"),
            ));
            cs.push(hist(
                &format!("https://h{i}.test/"),
                &format!("item h{i}"),
                1,
                5,
            ));
            cs.push(Candidate::new(
                &format!("cmd{i}"),
                Source::Command,
                &format!("item cmd {i}"),
                None,
            ));
            cs.push(Candidate::new(
                &format!("set{i}"),
                Source::Setting,
                &format!("item set {i}"),
                None,
            ));
            cs.push(Candidate::new(
                &format!("fav{i}"),
                Source::Favourite,
                &format!("item fav {i}"),
                Some(&format!("https://f{i}.test/")),
            ));
            cs.push(Candidate::suggestion(&format!("item sugg {i}")));
            cs.push(Candidate::new(
                &format!("pt{i}"),
                Source::PageText,
                "x",
                Some(&format!("https://p{i}.test/")),
            ));
        }
        let r = run("item", &cs);
        let kinds: Vec<_> = r.groups.iter().map(|g| (g.kind, g.results.len())).collect();
        assert_eq!(
            kinds,
            [
                (GroupKind::OpenTabs, 3),
                (GroupKind::Saved, 3),
                (GroupKind::Commands, 5),
                (GroupKind::Settings, 3),
                (GroupKind::History, 3),
                (GroupKind::PageText, 3),
                (GroupKind::Suggestions, 5)
            ]
        );
    }

    #[test]
    fn www_prefix_matches_tab_and_autofill() {
        let r = run("www.goo", &[tab("t1", "Search", "https://google.test/")]);
        assert!(matches!(r.top, Some(TopRow::Tab(_))));
        let r = run_with(
            "www.",
            &[],
            Some("facebook.test"),
            &LearnerScores::default(),
        );
        assert!(!matches!(r.top, Some(TopRow::Autofill(_))));
    }

    #[test]
    fn url_dedupe_keeps_path_case() {
        let cs = [
            tab("t", "My doc page", "https://Notes.test/A"),
            hist("https://notes.test/a", "My doc page", 1, 1),
        ];
        assert_eq!(
            run("page", &cs).groups.len(),
            2,
            "/A and /a are different pages"
        );
        let cs = [
            tab("t", "My doc page", "https://Notes.test/A"),
            hist("https://www.notes.TEST/A/", "My doc page", 1, 1),
        ];
        assert_eq!(run("page", &cs).groups.len(), 1);
    }

    #[test]
    fn page_text_keeps_bm25_order_under_cap() {
        let cs: Vec<_> = (0..6)
            .map(|i| {
                Candidate::new(
                    &format!("text:{}", 9 - i),
                    Source::PageText,
                    "t",
                    Some(&format!("https://p{i}.test/")),
                )
            })
            .collect();
        let r = run("t", &cs);
        assert_eq!(ids(&r.groups[0]), ["text:9", "text:8", "text:7"]);
    }

    #[test]
    fn empty_groups_dropped() {
        let r = run("zzzz", &[tab("a", "Alpha", "https://a.test/")]);
        assert!(r.groups.is_empty());
    }

    #[test]
    fn deterministic_on_ties() {
        let cs = [
            Candidate::new("b", Source::Command, "same", None),
            Candidate::new("a", Source::Command, "same", None),
            Candidate::new("c", Source::Command, "same", None),
        ];
        let first = ids(&run("same", &cs).groups[0])
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let rev: Vec<_> = cs.iter().rev().cloned().collect();
        let second = ids(&run("same", &rev).groups[0])
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        assert_eq!(first, ["a", "b", "c"]);
        assert_eq!(first, second);
    }

    #[test]
    fn empty_query_lists_tabs_only_newest_first() {
        let mut t1 = tab("old", "Old", "https://o.test/");
        t1.last_visit = 1;
        let mut t2 = tab("new", "New", "https://n.test/");
        t2.last_visit = 9;
        let r = run("  ", &[t1, t2, hist("https://h.test/", "H", 1, 1)]);
        assert!(r.top.is_none());
        assert_eq!(ids(&r.groups[0]), ["new", "old"]);
        assert_eq!(r.groups.len(), 1);
    }

    #[test]
    fn site_search_hint_and_active_top_row() {
        let reg = SiteSearchRegistry::with_defaults();
        let yt = reg.matching("yt").unwrap();
        let hint = Ranker::default().rank(&RankInput {
            query: "yt",
            candidates: &[],
            autofill_host: None,
            learner: &LearnerScores::default(),
            site_search: SiteSearchState::Hint(yt),
            now: 0,
        });
        assert_eq!(hint.tab_to_search.as_deref(), Some("YouTube"));
        assert!(matches!(hint.top, Some(TopRow::Search(_))));
        let active = Ranker::default().rank(&RankInput {
            query: "lofi beats",
            candidates: &[tab("t", "lofi", "https://l.test/")],
            autofill_host: None,
            learner: &LearnerScores::default(),
            site_search: SiteSearchState::Active(yt),
            now: 0,
        });
        assert_eq!(
            active.top,
            Some(TopRow::SiteSearch {
                name: "YouTube".into(),
                url: "https://www.youtube.com/results?search_query=lofi%20beats".into()
            })
        );
        assert!(active.groups.is_empty());
    }

    #[test]
    fn history_prefers_more_visits_and_recency() {
        let cs = [
            hist("https://a.test/", "doc", 1, 1_000_000 - 90 * 86_400),
            hist("https://b.test/", "doc", 9, 1_000_000 - 86_400),
        ];
        let r = run("doc", &cs);
        assert!(matches!(r.top, Some(TopRow::Tab(ref c)) if c.id == "hist:https://b.test/"));
        assert_eq!(ids(&r.groups[0]), ["hist:https://a.test/"]);
    }

    #[test]
    fn top_hit_is_the_frecent_host_match_not_a_title_match() {
        let now = 1_000_000;
        let cs = [
            hist("https://other.test/a", "Git tutorial", 50, now),
            hist("https://github.test/x", "Home", 5, now),
        ];
        let r = run("git", &cs);
        assert!(matches!(r.top, Some(TopRow::Tab(ref c)) if c.id == "hist:https://github.test/x"));
        assert_eq!(ids(&r.groups[0]), ["hist:https://other.test/a"]);
    }

    #[test]
    fn top_hit_prefers_the_more_visited_page_of_equal_match() {
        let now = 1_000_000;
        let cs = [
            hist("https://docs.test/a", "a", 2, now - 30 * 86_400),
            hist("https://docs.test/b", "b", 40, now - 30 * 86_400),
        ];
        let r = run("docs", &cs);
        assert!(matches!(r.top, Some(TopRow::Tab(ref c)) if c.id == "hist:https://docs.test/b"));
    }

    #[test]
    fn weak_title_match_or_typed_address_keeps_the_search_row() {
        let old = 1_000_000 - 90 * 86_400;
        let r = run("tutorial", &[hist("https://x.test/", "A tutorial", 1, old)]);
        assert_eq!(r.top, Some(TopRow::Search("tutorial".into())));
        let r = run("x.test", &[hist("https://x.test/p", "p", 9, 1_000_000)]);
        assert_eq!(r.top, Some(TopRow::Url("x.test".into())));
    }

    #[test]
    fn autofill_host_still_leads_the_top_hit() {
        let cs = [hist("https://github.test/x", "Home", 5, 1_000_000)];
        let r = run_with("git", &cs, Some("gitlab.test"), &LearnerScores::default());
        assert_eq!(r.top, Some(TopRow::Autofill("gitlab.test".into())));
    }

    #[test]
    fn no_panic_on_unicode_and_empty_title() {
        let cs = [
            Candidate::new("x", Source::Command, "", None),
            tab("t", "日本語のページ", "https://例え.test/"),
            tab("u", "İstanbul ǅ", "not a url"),
        ];
        for q in ["日本", "i̇s", "ǆ", "\u{0}", "  a  b  ", "%", "💥"] {
            let _ = run(q, &cs);
        }
    }
}
