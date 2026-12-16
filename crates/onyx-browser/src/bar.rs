//! The command bar's logic: the candidate index, the query pipeline that feeds the ranker, the
//! outcome of accepting a row, Cmd-K actions and the results learner. No UI here; the panel in
//! `onyx-app-mac` draws `BarView`s and calls the `apply_*` methods when workers answer.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use onyx_core::device::DeviceState;
use onyx_core::model::{Item, Parent, SidebarSection, TreeError};
use onyx_core::swift_codable::to_unix;
use onyx_core::tree::TabTree;
use onyx_core::url_input::{DisplayWarning, Navigation, RefusalReason, display, interpret};
use onyx_history::autofill::best_host;
use onyx_history::url_utils::is_likely_url;
use onyx_history::{
    Candidate, EngineList, Group, GroupKind, HostStat, LearnerScores, PageMatch, RankInput, Ranked,
    Ranker, Ranking, SiteSearchEntry, SiteSearchRegistry, SiteSearchState, Source, TopRow,
};
use onyx_settings::Registry;
use url::Url;
use uuid::Uuid;

use crate::commands::{CommandContext, CommandRegistry};
use crate::controller::Controller;
use crate::recorder::HistoryService;
use crate::runtime::TabRuntime;

/// Hosts need this many visits before the bar completes them inline.
const AUTOFILL_MIN_VISITS: u32 = 2;
/// Rows asked of history per keystroke; the ranker shows fewer.
const HISTORY_LIMIT: usize = 5;
/// Typed text longer than this is not sent to the database (the row for it still works).
const QUERY_CAP: usize = 256;
const SUGGESTION_MAX_CHARS: usize = 100;
const SUBTITLE_REST_MAX: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarMode {
    /// Cmd-T: Return opens a new tab.
    NewTab,
    /// Cmd-L: Return navigates the current tab; the current URL starts selected.
    Edit { current: Url },
}

/// Every tab of every space as ranker candidates, built when the bar opens (and again when the
/// tree changed while it stayed open).
pub struct BarIndex {
    candidates: Vec<Candidate>,
    subtitles: HashMap<String, String>,
    /// Set from `Event::TreeChanged`; the bar rebuilds only on open and when this is set.
    pub dirty: bool,
}

impl BarIndex {
    pub fn build(tree: &TabTree, device: &DeviceState, rt: &dyn TabRuntime) -> BarIndex {
        let open: HashSet<Uuid> = tree.items.iter().map(|i| i.id).collect();
        let mut candidates = Vec::new();
        let mut subtitles = HashMap::new();
        for space in tree.ordered_spaces() {
            let mut add = |item: &Item, source: Source| {
                if item.is_folder() || item.deleted_at.is_some() {
                    return;
                }
                let live = device.open_pages.get(&item.id);
                let Some(url) = live.map(|p| &p.url).or(item.url()) else {
                    return;
                };
                let custom = item.custom_title.as_deref().filter(|t| !t.is_empty());
                let page_title = live
                    .map(|p| p.title.as_str())
                    .or(item.page_title())
                    .unwrap_or("");
                let title = custom
                    .or(Some(page_title).filter(|t| !t.is_empty()))
                    .or(url.host_str())
                    .unwrap_or("Untitled");
                let id = format!("tab:{}", item.id);
                let last_active = device
                    .last_active
                    .as_ref()
                    .and_then(|m| m.get(&item.id))
                    .map_or(0, |&d| to_unix(d) as i64);
                let mut c = Candidate::new(&id, source, title, Some(url.as_str()));
                c.last_visit = last_active;
                candidates.push(c);
                let state = if rt.is_asleep(item.id) {
                    "sleeping"
                } else {
                    "switch"
                };
                subtitles.insert(id, format!("{} · {state}", space.name));
            };
            for item in tree.favorites(space.id) {
                add(item, Source::Favourite);
            }
            for row in tree.visible_rows(space.id, &open) {
                let source = match row.section {
                    SidebarSection::Pinned => Source::Pinned,
                    SidebarSection::Tabs => Source::OpenTab,
                };
                add(&row.item, source);
            }
        }
        BarIndex {
            candidates,
            subtitles,
            dirty: false,
        }
    }

    /// "Personal work · switch" style text for a tab candidate id.
    pub fn subtitle(&self, id: &str) -> Option<&str> {
        self.subtitles.get(id).map(String::as_str)
    }
}

/// A URL split for display: the real host first, never what sits before an `@`.
#[derive(Debug, PartialEq, Eq)]
pub struct Subtitle {
    pub host: String,
    pub rest: String,
    pub warning: Option<DisplayWarning>,
}

pub fn row_subtitle(url: &str) -> Subtitle {
    match Url::parse(url) {
        Ok(u) if u.host_str().is_some() => {
            let d = display(&u);
            Subtitle {
                host: d.host,
                rest: d.rest,
                warning: d.warning,
            }
        }
        _ => Subtitle {
            host: String::new(),
            rest: url.chars().take(SUBTITLE_REST_MAX).collect(),
            warning: None,
        },
    }
}

/// Typed text as a navigation: a web address or host opens, anything else is a search at engine
/// `engine_id`. Every typed-search path in the app goes through this, so they all build the same
/// URL (`EngineList::search_url_or_google`).
pub fn interpret_typed(text: &str, engines: &EngineList, engine_id: &str) -> Navigation {
    match interpret(text, "") {
        Navigation::Search(_) => {
            match Url::parse(&engines.search_url_or_google(engine_id, text.trim())) {
                Ok(u) => Navigation::Search(u),
                Err(_) => Navigation::Refused(RefusalReason::Empty),
            }
        }
        other => other,
    }
}

/// `typed` extended to the top row's host, or, once a `/` is typed, to its address without the
/// scheme: "git" gives "github.com". Matching ignores case and a leading `www.`; the typed text
/// keeps its own case. `None` when nothing longer starts with it.
pub fn complete_typed(typed: &str, top: Option<&TopRow>) -> Option<String> {
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return None;
    }
    let skip = typed
        .get(..4)
        .filter(|p| p.eq_ignore_ascii_case("www."))
        .map_or(0, str::len);
    let want = typed[skip..].to_ascii_lowercase();
    if want.is_empty() {
        return None;
    }
    let full = match top? {
        TopRow::Autofill(host) => host.clone(),
        TopRow::Tab(c) => {
            let u = Url::parse(c.url.as_deref()?).ok()?;
            let host = u.host_str()?.strip_prefix("www.").unwrap_or(u.host_str()?);
            if want.contains('/') {
                format!("{host}{}", u.path().trim_end_matches('/'))
            } else {
                host.to_owned()
            }
        }
        _ => return None,
    };
    let rest = full.to_ascii_lowercase().strip_prefix(&want)?.len();
    let tail = full.get(full.len() - rest..)?;
    (!tail.is_empty()).then(|| format!("{typed}{tail}"))
}

/// The entry whose keyword is the first word of `typed` and the text after it: "w rust".
fn keyword_search<'t>(typed: &'t str, sites: &[SiteSearchEntry]) -> Option<(usize, &'t str)> {
    let (first, rest) = typed.split_once(char::is_whitespace)?;
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let i = sites
        .iter()
        .position(|s| s.keywords.iter().any(|k| k.eq_ignore_ascii_case(first)))?;
    Some((i, rest))
}

/// Which kinds of result the bar offers (`bar.source_*` settings; search suggestions have
/// their own switch, `suggestions_on`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sources {
    pub history: bool,
    pub bookmarks: bool,
    pub tabs: bool,
}

impl Default for Sources {
    fn default() -> Self {
        Sources {
            history: true,
            bookmarks: true,
            tabs: true,
        }
    }
}

/// How many bookmark rows one query may add.
const BOOKMARK_LIMIT: usize = 5;

pub struct BarContext<'a> {
    pub sources: Sources,
    /// (title, url) of every bookmark, for the bookmark source.
    pub bookmarks: Vec<(String, String)>,
    pub history: &'a HistoryService,
    pub ranker: &'a Ranker,
    pub sites: &'a SiteSearchRegistry,
    pub engines: &'a EngineList,
    /// The selected search engine's id (`EngineList::template` resolves it).
    pub engine_id: &'a str,
    pub commands: &'a CommandRegistry,
    pub supported: &'a HashSet<&'static str>,
    pub command_ctx: CommandContext,
    /// Borrowed briefly per query, never held, so settings stay writable while the bar is open.
    pub settings: &'a RefCell<Registry>,
    /// The "search suggestions" setting.
    pub suggestions_on: bool,
    pub private: bool,
    /// Unix seconds.
    pub now: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BarView {
    pub ranking: Ranking,
    /// Page-text or suggestion answers are still expected for `token`.
    pub pending: bool,
    /// "Tab to search YouTube" while a site matches the typed text.
    pub tab_hint: Option<String>,
    /// Identifies this query; the workers echo it back through `apply_*`.
    pub token: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Initial {
    pub text: String,
    /// The app selects the whole text so typing replaces it.
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Current,
    NewTab,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BarOutcome {
    SwitchTab(Uuid),
    Open {
        url: Url,
        target: Target,
    },
    RunCommand(&'static str),
    ToggleSetting(&'static str),
    /// "Look it up: <query>": the app opens a written answer page for the query.
    LookUp(String),
    Refused(RefusalReason),
    Nothing,
}

/// The query after a "Look it up:" prefix (any case, spaces around it ignored); `None` for any
/// other text or an empty query.
pub fn lookup_query(typed: &str) -> Option<String> {
    const PREFIX: &str = "look it up:";
    let t = typed.trim_start();
    let head = t.get(..PREFIX.len())?;
    if !head.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let q = t[PREFIX.len()..].trim();
    (!q.is_empty()).then(|| q.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultRef {
    Top,
    Group(usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultAction {
    Switch,
    Open,
    OpenInNewTab,
    OpenInNewSpace,
    OpenInSplit,
    CopyLink,
    CloseTab,
    Sleep,
    Pin,
    Unpin,
    AddToFavourites,
    RemoveFromFavourites,
    MoveToSpace,
    DeleteFromHistory,
    Run,
    Toggle,
    Search,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ActionResult {
    Done,
    Copy(String),
    /// The action resolves to an outcome the app performs (open, switch, run, toggle).
    Outcome(BarOutcome),
    /// The app must finish it (a space picker, a split view).
    NeedsUi(ResultAction),
    /// The runtime refused (a protected tab will not sleep) or the row has no such target.
    Declined,
    Failed(TreeError),
}

pub struct BarSession<'a> {
    ctx: BarContext<'a>,
    mode: BarMode,
    index: BarIndex,
    commands: Vec<Candidate>,
    hosts: HashMap<String, HostStat>,
    typed: String,
    /// The last `set_query` text was longer than the one before: the user typed, not deleted.
    grew: bool,
    token: u64,
    /// Index into `ctx.sites.entries` once Tab-to-search is active.
    site_active: Option<usize>,
    text: Vec<PageMatch>,
    suggestions: Vec<String>,
    awaiting_text: bool,
    awaiting_suggestions: bool,
    ranking: Ranking,
}

impl<'a> BarSession<'a> {
    pub fn open(mode: BarMode, index: BarIndex, ctx: BarContext<'a>) -> BarSession<'a> {
        let commands = ctx.commands.candidates(&ctx.command_ctx, ctx.supported);
        let hosts = ctx.history.db().borrow().host_stats().unwrap_or_default();
        let mut s = BarSession {
            ctx,
            mode,
            index,
            commands,
            hosts,
            typed: String::new(),
            grew: false,
            token: 0,
            site_active: None,
            text: vec![],
            suggestions: vec![],
            awaiting_text: false,
            awaiting_suggestions: false,
            ranking: Ranking {
                top: None,
                groups: vec![],
                tab_to_search: None,
            },
        };
        s.ranking = s.rank();
        s
    }

    pub fn initial(&self) -> Initial {
        match &self.mode {
            BarMode::NewTab => Initial {
                text: String::new(),
                selected: false,
            },
            BarMode::Edit { current } => Initial {
                text: current.as_str().to_owned(),
                selected: true,
            },
        }
    }

    /// The whole field text to show while the user types: the typed text plus a completed rest
    /// (selected by the panel), from the top row's host or address. `None` after a deletion, with
    /// a space in the text, in a private window or while searching a site.
    pub fn completion(&self) -> Option<String> {
        if !self.grew || self.ctx.private || self.site_active.is_some() {
            return None;
        }
        complete_typed(&self.typed, self.ranking.top.as_ref())
    }

    /// Text for a tab row or a page-text row (its snippet).
    pub fn subtitle_for(&self, id: &str) -> Option<&str> {
        self.index.subtitle(id).or_else(|| {
            let url = id.strip_prefix("text:")?;
            self.text
                .iter()
                .find(|m| m.url == url)
                .map(|m| m.snippet.as_str())
        })
    }

    /// The synchronous path: tabs, saved, commands, settings, history, autofill and the learner.
    /// Page text and suggestions arrive later through `apply_*`.
    pub fn set_query(&mut self, typed: &str) -> BarView {
        self.token += 1;
        self.grew = typed.chars().count() > self.typed.chars().count();
        typed.clone_into(&mut self.typed);
        self.text.clear();
        self.suggestions.clear();
        let searching = !self.typed.trim().is_empty() && self.site_active.is_none();
        self.awaiting_text = searching;
        self.awaiting_suggestions = searching && self.want_suggestions(typed);
        self.refresh()
    }

    fn refresh(&mut self) -> BarView {
        self.ranking = self.rank();
        BarView {
            ranking: self.ranking.clone(),
            pending: self.awaiting_text || self.awaiting_suggestions,
            tab_hint: self
                .ranking
                .tab_to_search
                .as_ref()
                .map(|n| format!("Tab to search {n}")),
            token: self.token,
        }
    }

    fn site_hint(&self) -> Option<usize> {
        let t = self.typed.trim();
        if t.is_empty() || t.contains(char::is_whitespace) {
            return None;
        }
        self.ctx.sites.entries.iter().position(|s| s.matches(t))
    }

    fn rank(&self) -> Ranking {
        let typed = self.typed.trim();
        let sites = &self.ctx.sites.entries;
        let site_search = match (self.site_active, self.site_hint()) {
            (Some(i), _) => SiteSearchState::Active(&sites[i]),
            (None, Some(i)) => SiteSearchState::Hint(&sites[i]),
            (None, None) => SiteSearchState::Off,
        };
        let sources = self.ctx.sources;
        let mut candidates: Vec<Candidate> = self
            .index
            .candidates
            .iter()
            .filter(|c| {
                sources.tabs
                    || !matches!(
                        c.source,
                        Source::OpenTab | Source::Favourite | Source::Pinned
                    )
            })
            .cloned()
            .collect();
        let mut learner = LearnerScores::default();
        let mut autofill = None;
        if !typed.is_empty() && self.site_active.is_none() {
            let q: String = typed.chars().take(QUERY_CAP).collect();
            candidates.extend(self.commands.iter().cloned());
            let hits = self.ctx.settings.borrow().search_hits(&q);
            for hit in hits {
                candidates.push(Candidate::new(
                    &format!("set:{}", hit.key),
                    Source::Setting,
                    hit.label,
                    None,
                ));
            }
            if sources.bookmarks {
                let low = q.to_lowercase();
                for (title, url) in self
                    .ctx
                    .bookmarks
                    .iter()
                    .filter(|(t, u)| {
                        t.to_lowercase().contains(&low) || u.to_lowercase().contains(&low)
                    })
                    .take(BOOKMARK_LIMIT)
                {
                    candidates.push(Candidate::new(
                        &format!("bm:{url}"),
                        Source::History,
                        title,
                        Some(url),
                    ));
                }
            }
            let db = self.ctx.history.db().borrow();
            let found = if sources.history {
                db.search_history(&q, HISTORY_LIMIT).unwrap_or_default()
            } else {
                Vec::new()
            };
            for r in found {
                let mut c = Candidate::new(
                    &format!("hist:{}", r.url),
                    Source::History,
                    &r.title,
                    Some(&r.url),
                );
                c.visit_count = r.visit_count;
                c.last_visit = r.last_visit;
                candidates.push(c);
            }
            learner = db.learner_scores(&q, self.ctx.now).unwrap_or_default();
            autofill = if sources.history {
                best_host(&self.hosts, &q, AUTOFILL_MIN_VISITS)
            } else {
                None
            };
            drop(db);
            for m in &self.text {
                candidates.push(Candidate::new(
                    &format!("text:{}", m.url),
                    Source::PageText,
                    &m.title,
                    Some(&m.url),
                ));
            }
            candidates.extend(self.suggestions.iter().map(|s| Candidate::suggestion(s)));
        }
        let mut ranking = self.ctx.ranker.rank(&RankInput {
            query: typed,
            candidates: &candidates,
            autofill_host: autofill.as_deref(),
            learner: &learner,
            site_search,
            now: self.ctx.now,
        });
        self.lead_with_exact_tab(&mut ranking, typed);
        // "w rust": the plain search stays first; searching that site is the next row.
        if self.site_active.is_none()
            && let Some((i, rest)) = keyword_search(typed, sites)
            && let Some(url) = sites[i].search_url(rest)
        {
            let title = format!("Search {} for {rest}", sites[i].name);
            ranking.groups.insert(
                0,
                Group {
                    kind: GroupKind::SiteSearch,
                    results: vec![Ranked {
                        candidate: Candidate::new(
                            &format!("site:{url}"),
                            Source::History,
                            &title,
                            Some(&url),
                        ),
                        score: 0.0,
                    }],
                },
            );
        }
        ranking
    }

    /// Typed text that is exactly the address of an open tab leads, so Return switches to it
    /// instead of opening the page twice (of several copies, the one used last). Editing the
    /// current tab's own address never jumps to the tab itself.
    fn lead_with_exact_tab(&self, ranking: &mut Ranking, typed: &str) {
        if self.site_active.is_some() || !self.ctx.sources.tabs {
            return;
        }
        let edit = matches!(self.mode, BarMode::Edit { .. });
        let own = self.ctx.command_ctx.selected.map(|id| format!("tab:{id}"));
        let best = self
            .index
            .candidates
            .iter()
            .filter(|c| {
                matches!(
                    c.source,
                    Source::OpenTab | Source::Favourite | Source::Pinned
                )
            })
            .filter(|c| !(edit && Some(&c.id) == own.as_ref()))
            .filter(|c| {
                c.url
                    .as_deref()
                    .is_some_and(|u| crate::dupes::typed_names(typed, u))
            })
            .max_by_key(|c| c.last_visit);
        let Some(best) = best else { return };
        for g in &mut ranking.groups {
            g.results.retain(|r| r.candidate.id != best.id);
        }
        ranking.groups.retain(|g| !g.results.is_empty());
        ranking.top = Some(TopRow::Tab(best.clone()));
    }

    /// Tab: starts searching the matched site (and clears the field), or `None` so the panel
    /// moves focus as usual.
    pub fn press_tab(&mut self) -> Option<BarView> {
        if self.site_active.is_some() {
            return None;
        }
        let i = self.site_hint()?;
        self.site_active = Some(i);
        Some(self.set_query(""))
    }

    /// `None` when `token` is not the current query's.
    pub fn apply_text_matches(&mut self, token: u64, matches: Vec<PageMatch>) -> Option<BarView> {
        if token != self.token {
            return None;
        }
        self.text = matches;
        self.awaiting_text = false;
        Some(self.refresh())
    }

    /// `None` when `token` is not the current query's.
    pub fn apply_suggestions(&mut self, token: u64, list: Vec<String>) -> Option<BarView> {
        if token != self.token {
            return None;
        }
        self.suggestions = list;
        self.awaiting_suggestions = false;
        Some(self.refresh())
    }

    /// Whether the app may ask a remote service for suggestions for this text.
    pub fn want_suggestions(&self, typed: &str) -> bool {
        let t = typed.trim();
        if self.ctx.private
            || !self.ctx.suggestions_on
            || t.is_empty()
            || t.chars().count() > SUGGESTION_MAX_CHARS
            || is_likely_url(t)
        {
            return false;
        }
        // An `@` with a word touching it is a `user@host` form.
        let chars: Vec<char> = t.chars().collect();
        !chars.iter().enumerate().any(|(i, &c)| {
            c == '@'
                && (i == 0
                    || i + 1 == chars.len()
                    || !chars[i - 1].is_whitespace()
                    || !chars[i + 1].is_whitespace())
        })
    }

    /// The text to put back when the bar reopens within `secs` of closing.
    pub fn reopen_text(prev: &str, closed_at: i64, now: i64, secs: u32) -> Option<String> {
        (now - closed_at <= i64::from(secs) && !prev.is_empty()).then(|| prev.to_owned())
    }

    // MARK: - Accepting a row

    /// Engine template with the `{q}` placeholder `interpret` expects.
    /// Everything that opens a page goes through `interpret`, so a refused scheme never opens.
    fn go(&self, text: &str, target: Target) -> BarOutcome {
        match interpret_typed(text, self.ctx.engines, self.ctx.engine_id) {
            Navigation::Go(url) | Navigation::Search(url) => BarOutcome::Open { url, target },
            Navigation::Refused(r) => BarOutcome::Refused(r),
        }
    }

    fn candidate_at(&self, row: &ResultRef) -> Option<&Candidate> {
        match row {
            ResultRef::Top => match &self.ranking.top {
                Some(TopRow::Tab(c)) => Some(c),
                _ => None,
            },
            ResultRef::Group(g, i) => self
                .ranking
                .groups
                .get(*g)?
                .results
                .get(*i)
                .map(|r| &r.candidate),
        }
    }

    fn for_candidate(&self, c: &Candidate, target: Target) -> BarOutcome {
        match c.source {
            Source::OpenTab | Source::Favourite | Source::Pinned => {
                c.id.strip_prefix("tab:")
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .map_or(BarOutcome::Nothing, BarOutcome::SwitchTab)
            }
            Source::Command => {
                c.id.strip_prefix("cmd:")
                    .and_then(|id| self.ctx.commands.get(id))
                    .map_or(BarOutcome::Nothing, |cmd| BarOutcome::RunCommand(cmd.id))
            }
            Source::Setting => {
                c.id.strip_prefix("set:")
                    .and_then(|key| {
                        self.ctx
                            .settings
                            .borrow()
                            .search_hits("")
                            .into_iter()
                            .find(|h| h.key == key && h.value.is_boolean())
                    })
                    .map_or(BarOutcome::Nothing, |h| BarOutcome::ToggleSetting(h.key))
            }
            Source::History => c
                .url
                .as_deref()
                .map_or(BarOutcome::Nothing, |u| self.go(u, target)),
            // Words on a page: open it scrolled to the passage that matched.
            Source::PageText => c
                .url
                .as_deref()
                .map(|u| {
                    self.text
                        .iter()
                        .find(|m| m.url == u)
                        .map_or(u, |m| m.open_url.as_str())
                })
                .map_or(BarOutcome::Nothing, |u| self.go(u, target)),
            Source::Suggestion => {
                let e = self.ctx.engines;
                e.search_url(self.ctx.engine_id, &c.title)
                    .or_else(|| e.search_url("google", &c.title))
                    .map_or(BarOutcome::Nothing, |u| self.go(&u, target))
            }
        }
    }

    fn resolve(&self, row: &ResultRef, typed: &str, target: Target) -> BarOutcome {
        match row {
            ResultRef::Top => match &self.ranking.top {
                None => BarOutcome::Nothing,
                Some(TopRow::Tab(c)) => self.for_candidate(c, target),
                Some(TopRow::Autofill(host)) => self.go(host, target),
                Some(TopRow::Url(_) | TopRow::Search(_)) => match lookup_query(typed) {
                    Some(q) => BarOutcome::LookUp(q),
                    None => self.go(typed, target),
                },
                Some(TopRow::SiteSearch { url, .. }) => {
                    if typed.trim().is_empty() {
                        BarOutcome::Nothing
                    } else {
                        self.go(url, target)
                    }
                }
            },
            ResultRef::Group(..) => self
                .candidate_at(row)
                .map_or(BarOutcome::Nothing, |c| self.for_candidate(c, target)),
        }
    }

    fn default_target(&self, alt: bool) -> Target {
        let base = match self.mode {
            BarMode::NewTab => Target::NewTab,
            BarMode::Edit { .. } => Target::Current,
        };
        match (base, alt) {
            (t, false) => t,
            (Target::Current, true) => Target::NewTab,
            (Target::NewTab, true) => Target::Current,
        }
    }

    /// Return on a row. `alt` (Cmd-Return) flips the current tab and a new tab.
    pub fn accept(&mut self, row: &ResultRef, typed: &str, alt: bool) -> BarOutcome {
        let outcome = self.resolve(row, typed, self.default_target(alt));
        if !matches!(outcome, BarOutcome::Nothing | BarOutcome::Refused(_))
            && !self.ctx.private
            && let Some(chosen) = self.candidate_at(row).map(|c| c.id.clone())
        {
            let mut shown: Vec<&str> = vec![];
            if let Some(TopRow::Tab(c)) = &self.ranking.top {
                shown.push(&c.id);
            }
            shown.extend(
                self.ranking
                    .groups
                    .iter()
                    .flat_map(|g| g.results.iter().map(|r| r.candidate.id.as_str())),
            );
            // Best effort: a failed write only loses one lesson.
            let _ = self.ctx.history.db().borrow_mut().record_choice(
                typed,
                &chosen,
                &shown,
                self.ctx.now,
                self.ctx.private,
            );
        }
        outcome
    }

    // MARK: - Cmd-K actions

    pub fn actions_for(
        &self,
        row: &ResultRef,
        features: &HashSet<&'static str>,
    ) -> Vec<ResultAction> {
        use ResultAction::*;
        let Some(c) = self.candidate_at(row) else {
            return match (row, &self.ranking.top) {
                (ResultRef::Top, Some(TopRow::Url(_) | TopRow::Autofill(_))) => {
                    vec![Open, OpenInNewTab]
                }
                (ResultRef::Top, Some(TopRow::Search(_) | TopRow::SiteSearch { .. })) => {
                    vec![Search]
                }
                _ => vec![],
            };
        };
        match c.source {
            Source::OpenTab | Source::Favourite | Source::Pinned => {
                let mut v = vec![Switch, CopyLink, CloseTab];
                match c.source {
                    Source::Pinned => v.push(Unpin),
                    Source::OpenTab => v.push(Pin),
                    _ => {}
                }
                v.push(if c.source == Source::Favourite {
                    RemoveFromFavourites
                } else {
                    AddToFavourites
                });
                v.push(MoveToSpace);
                if features.contains("sleep") {
                    v.push(Sleep);
                }
                if features.contains("split") {
                    v.push(OpenInSplit);
                }
                v
            }
            Source::History | Source::PageText => {
                vec![
                    Open,
                    OpenInNewTab,
                    OpenInNewSpace,
                    CopyLink,
                    DeleteFromHistory,
                ]
            }
            Source::Command => vec![Run],
            Source::Setting => vec![Toggle],
            Source::Suggestion => vec![Search],
        }
    }

    pub fn perform(
        &mut self,
        action: ResultAction,
        row: &ResultRef,
        c: &mut Controller,
        rt: &mut dyn TabRuntime,
    ) -> ActionResult {
        use ResultAction::*;
        let cand = self.candidate_at(row).cloned();
        let tab = cand
            .as_ref()
            .and_then(|c| c.id.strip_prefix("tab:"))
            .and_then(|s| Uuid::parse_str(s).ok());
        let model =
            |r: Result<(), TreeError>| r.map_or_else(ActionResult::Failed, |()| ActionResult::Done);
        let in_space =
            |c: &Controller, item: Uuid, f: fn(Uuid) -> Parent| c.tree().space_id_of(item).map(f);
        match (action, tab) {
            (Switch, Some(id)) => ActionResult::Outcome(BarOutcome::SwitchTab(id)),
            (CloseTab, Some(id)) => model(c.close(id)),
            (Pin, Some(id)) => in_space(c, id, |space_id| Parent::Pinned { space_id })
                .map_or(ActionResult::Declined, |p| model(c.set_parent(id, p))),
            (Unpin | RemoveFromFavourites, Some(id)) => {
                in_space(c, id, |space_id| Parent::Tabs { space_id })
                    .map_or(ActionResult::Declined, |p| model(c.set_parent(id, p)))
            }
            (AddToFavourites, Some(id)) => {
                in_space(c, id, |space_id| Parent::Favorites { space_id })
                    .map_or(ActionResult::Declined, |p| model(c.set_parent(id, p)))
            }
            (Sleep, Some(id)) => {
                if rt.sleep(id) {
                    ActionResult::Done
                } else {
                    ActionResult::Declined
                }
            }
            (MoveToSpace | OpenInSplit, _) => ActionResult::NeedsUi(action),
            (CopyLink, _) => cand
                .and_then(|c| c.url)
                .map_or(ActionResult::Declined, ActionResult::Copy),
            (DeleteFromHistory, _) => {
                let Some(url) = cand.and_then(|c| c.url) else {
                    return ActionResult::Declined;
                };
                let deleted = self.ctx.history.db().borrow_mut().delete_url(&url);
                self.ctx.history.tidy();
                match deleted {
                    Ok(()) => ActionResult::Done,
                    Err(_) => ActionResult::Declined,
                }
            }
            (OpenInNewSpace, _) => {
                let Some(cand) = cand else {
                    return ActionResult::Declined;
                };
                let Navigation::Go(url) = interpret(cand.url.as_deref().unwrap_or(""), "") else {
                    return ActionResult::Declined;
                };
                let made = c
                    .new_space("New space", "circle", "#7C7C7C", false)
                    .and_then(|_| c.new_tab(url, &cand.title, SidebarSection::Tabs));
                model(made)
            }
            (Open | OpenInNewTab | Search, _) => {
                let base = if action == OpenInNewTab {
                    Target::NewTab
                } else {
                    self.default_target(false)
                };
                match self.resolve(row, &self.typed.clone(), base) {
                    BarOutcome::Nothing => ActionResult::Declined,
                    o => ActionResult::Outcome(o),
                }
            }
            (Run | Toggle, _) => match self.resolve(row, &self.typed.clone(), Target::Current) {
                BarOutcome::Nothing => ActionResult::Declined,
                o => ActionResult::Outcome(o),
            },
            _ => ActionResult::Declined,
        }
    }
}

/// Which group a ranking row sits in (a convenience for panels and tests).
pub fn group_kind(view: &BarView, group: usize) -> Option<GroupKind> {
    view.ranking.groups.get(group).map(|g| g.kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::PageRecorder;
    use crate::runtime::{MemoryUse, NoRuntime};
    use onyx_core::swift_codable::now as swift_now;
    use onyx_history::suggest::suggestions;
    use onyx_history::{Fetch, FetchError, Visit};
    use onyx_store::tabs::TabStore;
    use std::cell::RefCell;
    use std::rc::Rc;

    const NOW: i64 = 1_000_000;

    struct Env {
        _dir: tempfile::TempDir,
        c: RefCell<Controller>,
        svc: Rc<HistoryService>,
        ranker: Ranker,
        sites: SiteSearchRegistry,
        engines: EngineList,
        commands: CommandRegistry,
        supported: HashSet<&'static str>,
        settings: RefCell<Registry>,
        engine_id: String,
        suggestions_on: bool,
        sources: Sources,
        bookmarks: Vec<(String, String)>,
    }

    impl Env {
        fn new() -> Env {
            let dir = tempfile::tempdir().unwrap();
            let c = Controller::new(TabStore::open(dir.path().to_path_buf()), swift_now());
            let mut settings = Registry::default();
            settings.register("font.size", 14u32, "Font size", &["font", "text size"]);
            settings.register(
                "tabs.sound",
                true,
                "Show tab sound icon",
                &["audio", "sound"],
            );
            Env {
                _dir: dir,
                c: RefCell::new(c),
                svc: Rc::new(HistoryService::open_in_memory("default").unwrap()),
                ranker: Ranker::default(),
                sites: SiteSearchRegistry::with_defaults(),
                engines: EngineList::default(),
                commands: CommandRegistry::defaults(),
                supported: HashSet::new(),
                settings: RefCell::new(settings),
                engine_id: "google".into(),
                suggestions_on: true,
                sources: Sources::default(),
                bookmarks: Vec::new(),
            }
        }

        fn tab(&mut self, url: &str, title: &str) -> Uuid {
            self.c
                .borrow_mut()
                .new_tab(Url::parse(url).unwrap(), title, SidebarSection::Tabs)
                .unwrap();
            self.c.borrow().selected().unwrap()
        }

        fn visit(&self, url: &str, title: &str, at: i64) {
            let v = Visit { url, title, at };
            self.svc.db().borrow_mut().record_visit(&v, false).unwrap();
        }

        fn session(&self, mode: BarMode, private: bool) -> BarSession<'_> {
            self.session_rt(mode, private, &NoRuntime)
        }

        fn session_rt(&self, mode: BarMode, private: bool, rt: &dyn TabRuntime) -> BarSession<'_> {
            let index = BarIndex::build(self.c.borrow().tree(), self.c.borrow().device(), rt);
            BarSession::open(
                mode,
                index,
                BarContext {
                    history: &self.svc,
                    ranker: &self.ranker,
                    sites: &self.sites,
                    engines: &self.engines,
                    engine_id: &self.engine_id,
                    commands: &self.commands,
                    supported: &self.supported,
                    command_ctx: CommandContext::from(&self.c.borrow()),
                    settings: &self.settings,
                    suggestions_on: self.suggestions_on,
                    sources: self.sources,
                    bookmarks: self.bookmarks.clone(),
                    private,
                    now: NOW,
                },
            )
        }
    }

    fn ids(v: &BarView, kind: GroupKind) -> Vec<String> {
        v.ranking
            .groups
            .iter()
            .filter(|g| g.kind == kind)
            .flat_map(|g| g.results.iter().map(|r| r.candidate.id.clone()))
            .collect()
    }

    fn group_of(v: &BarView, kind: GroupKind) -> usize {
        v.ranking
            .groups
            .iter()
            .position(|g| g.kind == kind)
            .unwrap()
    }

    struct Asleep(HashSet<Uuid>);
    impl TabRuntime for Asleep {
        fn is_asleep(&self, i: Uuid) -> bool {
            self.0.contains(&i)
        }
        fn memory(&self, _: Uuid) -> Option<MemoryUse> {
            None
        }
        fn sleep(&mut self, i: Uuid) -> bool {
            self.0.insert(i)
        }
    }

    // MARK: - Results

    #[test]
    fn an_exactly_typed_open_page_leads_and_return_switches_to_it() {
        let mut env = Env::new();
        let old = env.tab("https://docs.test/guide?utm_source=n", "Guide");
        env.visit("https://docs.test/guide", "Guide", NOW - 100);
        let _newer = env.tab("https://docs.test/guide#intro", "Guide again");
        let _other = env.tab("https://docs.test/guide/more", "More");
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("https://docs.test/guide");
        let Some(TopRow::Tab(c)) = &v.ranking.top else {
            panic!("{:?}", v.ranking.top)
        };
        assert_eq!(
            c.url
                .as_deref()
                .map(|u| u.starts_with("https://docs.test/guide")),
            Some(true)
        );
        assert!(c.id.starts_with("tab:"));
        assert!(ids(&v, GroupKind::OpenTabs).iter().all(|i| *i != c.id));
        // the scheme may be left out
        let v = s.set_query("docs.test/guide");
        assert!(matches!(v.ranking.top, Some(TopRow::Tab(_))));
        // a longer address is not an exact match
        let v = s.set_query("https://docs.test/gui");
        assert!(!matches!(v.ranking.top, Some(TopRow::Tab(_))));
        let _ = old;
    }

    #[test]
    fn editing_the_current_address_does_not_jump_to_the_tab_itself() {
        let mut env = Env::new();
        let _ = env.tab("https://docs.test/guide", "Guide");
        let mut s = env.session(
            BarMode::Edit {
                current: Url::parse("https://docs.test/guide").unwrap(),
            },
            false,
        );
        let v = s.set_query("https://docs.test/guide");
        assert!(!matches!(v.ranking.top, Some(TopRow::Tab(_))));
    }

    #[test]
    fn typed_prefix_tab_leads_and_return_switches() {
        let mut env = Env::new();
        let id = env.tab("https://github.test/x", "GitHub");
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("git");
        assert!(matches!(v.ranking.top, Some(TopRow::Tab(_))));
        assert_eq!(
            s.accept(&ResultRef::Top, "git", false),
            BarOutcome::SwitchTab(id)
        );
    }

    #[test]
    fn open_tab_in_other_space_is_found() {
        let mut env = Env::new();
        let first = env.c.borrow().current_space();
        env.c
            .borrow_mut()
            .new_space("Work", "circle", "#7C7C7C", false)
            .unwrap();
        let id = env.tab("https://elsewhere.test/", "Elsewhere");
        env.c.borrow_mut().switch_space(first).unwrap();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("elsew");
        assert!(matches!(v.ranking.top, Some(TopRow::Tab(ref c)) if c.id == format!("tab:{id}")));
        assert_eq!(s.subtitle_for(&format!("tab:{id}")), Some("Work · switch"));
    }

    #[test]
    fn favourite_and_pinned_are_in_saved_group() {
        let mut env = Env::new();
        let (a, b) = (
            env.tab("https://alpha.test/", "Alpha docs"),
            env.tab("https://alpine.test/", "Alpha notes"),
        );
        let space = env.c.borrow().current_space();
        env.c
            .borrow_mut()
            .set_parent(a, Parent::Favorites { space_id: space })
            .unwrap();
        env.c
            .borrow_mut()
            .set_parent(b, Parent::Pinned { space_id: space })
            .unwrap();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("alpha");
        let mut saved = ids(&v, GroupKind::Saved);
        saved.sort();
        let mut want = vec![format!("tab:{a}"), format!("tab:{b}")];
        want.sort();
        assert_eq!(saved, want);
    }

    #[test]
    fn empty_query_lists_recent_tabs_only() {
        let mut env = Env::new();
        env.tab("https://one.test/", "One");
        env.visit("https://hist.test/", "Hist", 10);
        env.supported.insert("new-space");
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("");
        assert_eq!(v.ranking.top, None);
        assert!(
            v.ranking
                .groups
                .iter()
                .all(|g| g.kind == GroupKind::OpenTabs)
        );
        assert_eq!(v.ranking.groups.len(), 1);
        assert!(!v.pending);
    }

    #[test]
    fn edit_mode_selects_current_url() {
        let env = Env::new();
        let current = Url::parse("https://cur.test/page").unwrap();
        let s = env.session(BarMode::Edit { current }, false);
        assert_eq!(
            s.initial(),
            Initial {
                text: "https://cur.test/page".into(),
                selected: true
            }
        );
        let s = env.session(BarMode::NewTab, false);
        assert_eq!(s.initial().text, "");
    }

    #[test]
    fn sleeping_tab_subtitle_says_sleeping() {
        let mut env = Env::new();
        let id = env.tab("https://nap.test/", "Nap");
        let rt = Asleep(HashSet::from([id]));
        let s = env.session_rt(BarMode::NewTab, false, &rt);
        assert!(
            s.subtitle_for(&format!("tab:{id}"))
                .unwrap()
                .contains("sleeping")
        );
    }

    #[test]
    fn settings_hit_for_typed_font() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("font");
        assert_eq!(ids(&v, GroupKind::Settings), vec!["set:font.size"]);
    }

    #[test]
    fn settings_stay_writable_while_the_bar_is_open() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("font");
        env.settings.borrow_mut().toggle_bool("font.size");
        assert_eq!(
            ids(&s.set_query("font"), GroupKind::Settings),
            vec!["set:font.size"]
        );
    }

    #[test]
    fn command_hidden_until_supported() {
        let mut env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        assert!(ids(&s.set_query("new space"), GroupKind::Commands).is_empty());
        env.supported.insert("new-space");
        let mut s = env.session(BarMode::NewTab, false);
        assert_eq!(
            ids(&s.set_query("new space"), GroupKind::Commands),
            vec!["cmd:new-space"]
        );
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
    fn local_keystroke_under_16ms_on_50k_rows() {
        use std::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let svc = HistoryService::open(&dir.path().join("h.db"), "default").unwrap();
        let urls: Vec<String> = (0..50_000)
            .map(|i| format!("https://site{}.test/page/{i}", i % 900))
            .collect();
        let titles: Vec<String> = (0..50_000)
            .map(|i| format!("Page number {i} about topic {}", i % 77))
            .collect();
        let visits: Vec<Visit> = (0..50_000)
            .map(|i| Visit {
                url: &urls[i],
                title: &titles[i],
                at: 500_000 + i as i64,
            })
            .collect();
        svc.db().borrow_mut().import_visits(&visits, false).unwrap();

        let mut env = Env::new();
        env.svc = Rc::new(svc);
        for i in 0..300 {
            env.tab(&format!("https://tab{i}.test/"), &format!("Tab {i} notes"));
        }
        let mut s = env.session(BarMode::NewTab, false);
        let text = "page number 123 about topic 5 and some more words to grow";
        let mut times = vec![];
        for n in 1..=200usize {
            let typed: String = text.chars().cycle().take(n % 56 + 1).collect();
            let t = Instant::now();
            s.set_query(&typed);
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        let (p50, p95, max) = (times[100], times[189], times[199]);
        println!("p50 {p50:.2} ms, p95 {p95:.2} ms, max {max:.2} ms");
        assert!(p95 < 16.0 && max < 32.0, "p95 {p95} max {max}");
    }

    // MARK: - Async

    #[test]
    fn stale_text_matches_are_ignored() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let old = s.set_query("ru").token;
        let new = s.set_query("rus").token;
        let m = || {
            vec![PageMatch {
                url: "https://p.test/".into(),
                title: "P".into(),
                snippet: "s".into(),
                open_url: "https://p.test/#:~:text=s".into(),
            }]
        };
        assert_eq!(s.apply_text_matches(old, m()), None);
        let v = s.apply_text_matches(new, m()).unwrap();
        assert_eq!(ids(&v, GroupKind::PageText), vec!["text:https://p.test/"]);
        assert_eq!(s.subtitle_for("text:https://p.test/"), Some("s"));
    }

    #[test]
    fn words_on_page_row_opens_scrolled_to_the_passage() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let token = s.set_query("fluorine bond").token;
        let jump = "https://p.test/a#:~:text=the%20carbon%20fluorine%20bond";
        let v = s
            .apply_text_matches(
                token,
                vec![PageMatch {
                    url: "https://p.test/a".into(),
                    title: "Paper".into(),
                    snippet: "the carbon fluorine bond".into(),
                    open_url: jump.into(),
                }],
            )
            .unwrap();
        let g = group_of(&v, GroupKind::PageText);
        let (url, _) = open_url(s.accept(&ResultRef::Group(g, 0), "fluorine bond", false));
        assert_eq!(url.as_str(), jump);
    }

    #[test]
    fn stale_suggestions_are_ignored() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let old = s.set_query("ru").token;
        let v = s.set_query("rus");
        assert!(v.pending);
        assert_eq!(s.apply_suggestions(old, vec!["rust".into()]), None);
        let v = s.apply_suggestions(v.token, vec!["rust".into()]).unwrap();
        assert_eq!(ids(&v, GroupKind::Suggestions), vec!["sugg:rust"]);
    }

    struct Failing;
    impl Fetch for Failing {
        fn get(&self, _: &str) -> Result<String, FetchError> {
            Err(FetchError("offline".into()))
        }
    }

    #[test]
    fn suggestions_failure_keeps_local_results() {
        let mut env = Env::new();
        env.tab("https://rust.test/", "Rust book");
        let mut s = env.session(BarMode::NewTab, false);
        let before = s.set_query("rust");
        let list = suggestions(&Failing, "rust", 5);
        assert!(
            list.is_empty(),
            "a failed fetch yields nothing for the app to apply"
        );
        let after = s.apply_suggestions(before.token, list).unwrap();
        assert_eq!(after.ranking, before.ranking);
    }

    #[test]
    fn no_suggestion_request_when_private_or_urllike_or_off() {
        let mut env = Env::new();
        let want = |env: &Env, private: bool, t: &str| {
            env.session(BarMode::NewTab, private).want_suggestions(t)
        };
        assert!(want(&env, false, "rust lifetimes"));
        assert!(!want(&env, true, "rust lifetimes"));
        assert!(!want(&env, false, "example.com/path"));
        assert!(!want(&env, false, "user@host"));
        assert!(want(&env, false, "who is @ home"));
        assert!(!want(&env, false, &"a".repeat(101)));
        assert!(want(&env, false, &"a".repeat(100)));
        assert!(!want(&env, false, "  "));
        env.suggestions_on = false;
        assert!(!want(&env, false, "rust lifetimes"));
        // A private session never marks suggestions as pending.
        env.suggestions_on = true;
        let mut s = env.session(BarMode::NewTab, true);
        assert!(
            s.set_query("rust lifetimes").pending,
            "page text is still searched locally"
        );
        let v = s.apply_text_matches(s.token, vec![]).unwrap();
        assert!(!v.pending);
    }

    // MARK: - Tab to search

    #[test]
    fn tab_after_yt_enters_site_search_and_clears_field() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("yt");
        assert_eq!(v.tab_hint.as_deref(), Some("Tab to search YouTube"));
        let v = s.press_tab().unwrap();
        assert_eq!(v.ranking.top, None, "the field is cleared");
        let v = s.set_query("cats");
        assert!(matches!(v.ranking.top, Some(TopRow::SiteSearch { .. })));
        assert!(!v.pending, "no remote lookups while searching a site");
        assert!(s.press_tab().is_none());
    }

    #[test]
    fn tab_without_match_returns_none() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("zzzzqq");
        assert!(s.press_tab().is_none());
        s.set_query("two words");
        assert!(s.press_tab().is_none());
    }

    // MARK: - Hostile text

    #[test]
    fn hostile_inputs_never_panic() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let big = "line one\nline two\r\n".repeat(600);
        for typed in [
            "",
            " ",
            &big,
            "\" OR *",
            "NEAR(",
            "'; DROP TABLE history;--",
            "🦀🦀 rust",
            "مرحبا بالعالم",
            "\u{FFFD}",
            "\0\0",
            "%",
            "{q}",
            "javascript:alert(1)",
        ] {
            let v = s.set_query(typed);
            let _ = s.accept(&ResultRef::Top, typed, false);
            let _ = s.accept(&ResultRef::Group(0, 0), typed, true);
            let _ = s.apply_text_matches(v.token, vec![]);
            let _ = s.actions_for(&ResultRef::Top, &HashSet::new());
        }
    }

    #[test]
    fn userinfo_url_row_shows_real_host_and_warning() {
        let sub = row_subtitle("https://google.com@evil.test/");
        assert_eq!(sub.host, "evil.test");
        assert_eq!(sub.warning, Some(DisplayWarning::UserinfoStripped));
        let junk = row_subtitle(&"x".repeat(500));
        assert_eq!(junk.rest.len(), 120);
        assert_eq!(junk.host, "");
    }

    #[test]
    fn mixed_script_history_host_is_punycode() {
        let sub = row_subtitle("https://\u{0430}pple.test/");
        assert!(sub.host.starts_with("xn--"), "{}", sub.host);
        assert_eq!(sub.warning, Some(DisplayWarning::MixedScriptHost));
    }

    #[test]
    fn reopen_text_kept_for_45s_then_dropped() {
        assert_eq!(
            BarSession::reopen_text("abc", 100, 145, 45),
            Some("abc".into())
        );
        assert_eq!(BarSession::reopen_text("abc", 100, 146, 45), None);
        assert_eq!(BarSession::reopen_text("", 100, 101, 45), None);
    }

    // MARK: - Outcomes

    fn open_url(o: BarOutcome) -> (Url, Target) {
        match o {
            BarOutcome::Open { url, target } => (url, target),
            other => panic!("expected Open, got {other:?}"),
        }
    }

    #[test]
    fn return_on_open_tab_switches() {
        let mut env = Env::new();
        let id = env.tab("https://news.test/", "Daily news");
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("daily");
        assert_eq!(
            s.accept(&ResultRef::Top, "daily", false),
            BarOutcome::SwitchTab(id)
        );
    }

    #[test]
    fn alt_return_flips_current_and_new_tab() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("example.com");
        assert_eq!(
            open_url(s.accept(&ResultRef::Top, "example.com", false)).1,
            Target::NewTab
        );
        assert_eq!(
            open_url(s.accept(&ResultRef::Top, "example.com", true)).1,
            Target::Current
        );
        let mut s = env.session(
            BarMode::Edit {
                current: Url::parse("https://a.test/").unwrap(),
            },
            false,
        );
        s.set_query("example.com");
        assert_eq!(
            open_url(s.accept(&ResultRef::Top, "example.com", false)).1,
            Target::Current
        );
        assert_eq!(
            open_url(s.accept(&ResultRef::Top, "example.com", true)).1,
            Target::NewTab
        );
    }

    #[test]
    fn typed_url_opens_https() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("example.com/a");
        let (url, _) = open_url(s.accept(&ResultRef::Top, "example.com/a", false));
        assert_eq!(url.as_str(), "https://example.com/a");
    }

    #[test]
    fn typed_search_uses_selected_engine() {
        let mut env = Env::new();
        env.engine_id = "duckDuckGo".into();
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("rust lifetimes");
        let (url, _) = open_url(s.accept(&ResultRef::Top, "rust lifetimes", false));
        assert_eq!(url.host_str(), Some("duckduckgo.com"));
        assert!(url.query().unwrap().starts_with("q=rust"));
    }

    #[test]
    fn typed_text_is_an_address_or_a_search_built_one_way() {
        let (engines, _) = onyx_history::search_sets(&[onyx_history::UserEngine {
            id: "k1".into(),
            name: "Path".into(),
            keyword: "p".into(),
            url: "https://x.test/search/%s".into(),
        }]);
        // An address opens as it is; a sentence searches with %20, not +, even in a path.
        assert!(matches!(
            interpret_typed("example.com/a", &engines, "custom:k1"),
            Navigation::Go(_)
        ));
        let Navigation::Search(u) = interpret_typed("a b+c", &engines, "custom:k1") else {
            panic!("a search")
        };
        assert_eq!(u.as_str(), "https://x.test/search/a%20b%2Bc");
        // An unknown engine id searches Google rather than failing.
        let Navigation::Search(u) = interpret_typed("a b", &engines, "custom:gone") else {
            panic!("a search")
        };
        assert_eq!(u.as_str(), "https://www.google.com/search?q=a%20b");
        assert!(matches!(
            interpret_typed("javascript:alert(1)", &engines, "google"),
            Navigation::Refused(_)
        ));
    }

    #[test]
    fn a_custom_engine_can_be_the_default_search() {
        let mut env = Env::new();
        env.engines.custom.push(onyx_history::CustomEngine {
            id: "custom:w".into(),
            name: "Wiki".into(),
            template: "https://wiki.test/?s={query}".into(),
        });
        env.engine_id = "custom:w".into();
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("rust lifetimes");
        let (url, _) = open_url(s.accept(&ResultRef::Top, "rust lifetimes", false));
        assert_eq!(url.host_str(), Some("wiki.test"));
        assert!(url.query().unwrap().starts_with("s=rust"));
    }

    #[test]
    fn suggestion_row_opens_engine_search() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("rus");
        let v = s
            .apply_suggestions(v.token, vec!["rust book".into()])
            .unwrap();
        let g = group_of(&v, GroupKind::Suggestions);
        let (url, _) = open_url(s.accept(&ResultRef::Group(g, 0), "rus", false));
        assert_eq!(url.host_str(), Some("www.google.com"));
        assert!(url.query().unwrap().contains("rust%20book"));
    }

    #[test]
    fn site_search_active_opens_site_url() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("yt");
        s.press_tab().unwrap();
        s.set_query("cats");
        let (url, _) = open_url(s.accept(&ResultRef::Top, "cats", false));
        assert!(url.host_str().unwrap().contains("youtube"));
        s.set_query("");
        assert_eq!(s.accept(&ResultRef::Top, "", false), BarOutcome::Nothing);
    }

    #[test]
    fn keyword_then_text_adds_a_site_row_after_the_plain_search() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("yt rust talks");
        // The plain search stays on top, so an ordinary "yt ..." sentence is never hijacked.
        assert!(matches!(v.ranking.top, Some(TopRow::Search(_))));
        let (url, _) = open_url(s.accept(&ResultRef::Top, "yt rust talks", false));
        assert!(url.host_str().unwrap().contains("google"));
        let g = group_of(&v, GroupKind::SiteSearch);
        let (url, _) = open_url(s.accept(&ResultRef::Group(g, 0), "yt rust talks", false));
        assert!(url.host_str().unwrap().contains("youtube"));
        assert!(url.query().unwrap().contains("rust%20talks"));
        // A keyword alone waits for Tab, and unknown first words add no site row.
        let v = s.set_query("yt");
        assert!(
            v.ranking
                .groups
                .iter()
                .all(|g| g.kind != GroupKind::SiteSearch)
        );
        let v = s.set_query("zzz rust");
        assert!(
            v.ranking
                .groups
                .iter()
                .all(|g| g.kind != GroupKind::SiteSearch)
        );
        let v = s.set_query("so long and thanks");
        assert!(matches!(v.ranking.top, Some(TopRow::Search(_))));
    }

    #[test]
    fn javascript_and_data_urls_are_refused_not_opened() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        for typed in ["javascript:alert(1)", "JaVaScRiPt:x"] {
            s.set_query(typed);
            assert_eq!(
                s.accept(&ResultRef::Top, typed, false),
                BarOutcome::Refused(RefusalReason::JavascriptScheme),
                "{typed}"
            );
        }
        // data: is never opened as a page; it becomes a plain search.
        s.set_query(" data:text/html,x");
        match s.accept(&ResultRef::Top, " data:text/html,x", false) {
            BarOutcome::Open { url, .. } => assert!(matches!(url.scheme(), "http" | "https")),
            BarOutcome::Refused(_) | BarOutcome::Nothing => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn userinfo_url_opens_the_real_host_only() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let typed = "https://google.com@evil.test";
        s.set_query(typed);
        let (url, _) = open_url(s.accept(&ResultRef::Top, typed, false));
        assert_eq!(url.host_str(), Some("evil.test"));
        assert_eq!(
            row_subtitle(typed).warning,
            Some(DisplayWarning::UserinfoStripped)
        );
    }

    #[test]
    fn source_switches_hide_history_tabs_and_add_bookmarks() {
        let mut env = Env::new();
        env.visit("https://hist.test/", "oddity page", 10);
        env.tab("https://tab.test/", "oddity tab");
        env.bookmarks = vec![("oddity mark".into(), "https://mark.test/".into())];
        let titles = |env: &Env| -> Vec<String> {
            let mut s = env.session(BarMode::NewTab, false);
            let v = s.set_query("oddity");
            let mut t: Vec<String> = v
                .ranking
                .groups
                .iter()
                .flat_map(|g| g.results.iter().map(|r| r.candidate.title.clone()))
                .collect();
            if let Some(TopRow::Tab(c)) = &v.ranking.top {
                t.push(c.title.clone());
            }
            t
        };
        let all = titles(&env);
        assert!(all.contains(&"oddity page".to_string()), "{all:?}");
        assert!(all.contains(&"oddity mark".to_string()), "{all:?}");
        env.sources.history = false;
        let t = titles(&env);
        assert!(!t.contains(&"oddity page".to_string()), "{t:?}");
        env.sources.bookmarks = false;
        env.sources.tabs = false;
        let t = titles(&env);
        assert!(
            !t.contains(&"oddity mark".to_string()) && !t.contains(&"oddity tab".to_string()),
            "{t:?}"
        );
    }

    #[test]
    fn history_row_with_odd_scheme_goes_through_interpret() {
        let env = Env::new();
        env.visit("https://ok.test/", "oddity", 10);
        // A hostile row injected straight into the candidate list.
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("oddity");
        let g = group_of(&v, GroupKind::History);
        assert!(matches!(
            s.accept(&ResultRef::Group(g, 0), "oddity", false),
            BarOutcome::Open { .. }
        ));
        s.ranking.groups[g].results[0].candidate.url = Some("javascript:alert(1)".into());
        assert_eq!(
            s.accept(&ResultRef::Group(g, 0), "oddity", false),
            BarOutcome::Refused(RefusalReason::JavascriptScheme)
        );
        s.ranking.groups[g].results[0].candidate.url = Some("data:text/html,x".into());
        match s.accept(&ResultRef::Group(g, 0), "oddity", false) {
            BarOutcome::Open { url, .. } => assert_ne!(url.scheme(), "data"),
            other => panic!("{other:?}"),
        }
    }

    // MARK: - Learner

    fn two_history_rows(env: &Env) {
        env.visit("https://ex.test/a", "Example a", 500);
        env.visit("https://ex.test/b", "Example b", 500);
    }

    #[test]
    fn choice_is_learned_and_ranks_higher_next_time() {
        let env = Env::new();
        two_history_rows(&env);
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("exam");
        let g = group_of(&v, GroupKind::History);
        assert_eq!(ids(&v, GroupKind::History)[0], "hist:https://ex.test/a");
        s.accept(&ResultRef::Group(g, 1), "exam", false);
        let v = s.set_query("exam");
        // The learned row now leads, as the top hit.
        assert!(matches!(&v.ranking.top, Some(TopRow::Tab(c)) if c.id == "hist:https://ex.test/b"));
    }

    #[test]
    fn return_on_the_top_hit_opens_it_and_on_autofill_opens_the_host() {
        let env = Env::new();
        env.visit("https://hubspot.test/p", "Hubspot", 5);
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("hubs");
        assert!(matches!(v.ranking.top, Some(TopRow::Tab(_))));
        match s.accept(&ResultRef::Top, "hubs", false) {
            BarOutcome::Open { url, target } => {
                assert_eq!(url.as_str(), "https://hubspot.test/p");
                assert_eq!(target, Target::NewTab);
            }
            other => panic!("{other:?}"),
        }
        env.visit("https://hubspot.test/q", "Q", 6);
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("hubs");
        assert_eq!(v.ranking.top, Some(TopRow::Autofill("hubspot.test".into())));
        match s.accept(&ResultRef::Top, "hubs", false) {
            BarOutcome::Open { url, .. } => assert_eq!(url.as_str(), "https://hubspot.test/"),
            other => panic!("{other:?}"),
        }
    }

    // MARK: - Inline completion

    fn hit(url: &str) -> TopRow {
        TopRow::Tab(Candidate::new("hist:x", Source::History, "T", Some(url)))
    }

    #[test]
    fn completes_host_keeping_typed_case_and_www() {
        let top = TopRow::Autofill("github.com".into());
        assert_eq!(
            complete_typed("git", Some(&top)).as_deref(),
            Some("github.com")
        );
        assert_eq!(
            complete_typed("GIT", Some(&top)).as_deref(),
            Some("GIThub.com")
        );
        assert_eq!(
            complete_typed("www.gi", Some(&top)).as_deref(),
            Some("www.github.com")
        );
        assert_eq!(
            complete_typed("github.com", Some(&top)),
            None,
            "nothing left to add"
        );
        assert_eq!(complete_typed("www.", Some(&top)), None);
        assert_eq!(complete_typed("", Some(&top)), None);
        assert_eq!(
            complete_typed("hub", Some(&top)),
            None,
            "prefix only, not substring"
        );
        assert_eq!(
            complete_typed("git hub", Some(&top)),
            None,
            "no completing past a space"
        );
    }

    #[test]
    fn completes_a_hit_to_its_host_then_its_path() {
        let top = hit("https://www.example.test/docs/intro/");
        assert_eq!(
            complete_typed("ex", Some(&top)).as_deref(),
            Some("example.test")
        );
        assert_eq!(
            complete_typed("example.test/do", Some(&top)).as_deref(),
            Some("example.test/docs/intro")
        );
        assert_eq!(complete_typed("example.test/x", Some(&top)), None);
        assert_eq!(
            complete_typed("ex", Some(&TopRow::Search("ex".into()))),
            None
        );
    }

    #[test]
    fn session_completes_only_while_typing_forward() {
        let env = Env::new();
        for _ in 0..3 {
            env.visit("https://github.test/", "GitHub", 10);
        }
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("gi");
        assert_eq!(s.completion().as_deref(), Some("github.test"));
        s.set_query("git");
        assert_eq!(s.completion().as_deref(), Some("github.test"));
        // Backspace on the selected completion leaves "git" again: no completion.
        s.set_query("git");
        assert_eq!(s.completion(), None);
        s.set_query("gi");
        assert_eq!(
            s.completion(),
            None,
            "deleting a character does not complete"
        );
        s.set_query("git ");
        assert_eq!(s.completion(), None);
    }

    #[test]
    fn private_session_never_completes() {
        let env = Env::new();
        for _ in 0..3 {
            env.visit("https://github.test/", "GitHub", 10);
        }
        let mut s = env.session(BarMode::NewTab, true);
        s.set_query("git");
        assert_eq!(s.completion(), None);
    }

    #[test]
    fn private_session_learns_nothing() {
        let env = Env::new();
        two_history_rows(&env);
        let mut s = env.session(BarMode::NewTab, true);
        let v = s.set_query("exam");
        let g = group_of(&v, GroupKind::History);
        assert!(matches!(
            s.accept(&ResultRef::Group(g, 1), "exam", false),
            BarOutcome::Open { .. }
        ));
        let learned = env.svc.db().borrow().learner_scores("exam", NOW).unwrap();
        assert!(learned.0.is_empty());
    }

    #[test]
    fn refused_and_nothing_are_not_learned() {
        let env = Env::new();
        two_history_rows(&env);
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("exam");
        let g = group_of(&v, GroupKind::History);
        s.ranking.groups[g].results[1].candidate.url = Some("javascript:1".into());
        assert!(matches!(
            s.accept(&ResultRef::Group(g, 1), "exam", false),
            BarOutcome::Refused(_)
        ));
        assert_eq!(
            s.accept(&ResultRef::Group(9, 9), "exam", false),
            BarOutcome::Nothing
        );
        let learned = env.svc.db().borrow().learner_scores("exam", NOW).unwrap();
        assert!(learned.0.is_empty());
    }

    // MARK: - Actions

    #[test]
    fn tab_actions_hide_split_and_sleep_until_features_enabled() {
        use ResultAction::*;
        let mut env = Env::new();
        env.tab("https://act.test/", "Action tab");
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("action");
        let none = HashSet::new();
        let base = s.actions_for(&ResultRef::Top, &none);
        assert!(!base.contains(&Sleep) && !base.contains(&OpenInSplit));
        assert!(base.contains(&Pin) && base.contains(&MoveToSpace) && base.contains(&CloseTab));
        let both = s.actions_for(&ResultRef::Top, &HashSet::from(["sleep", "split"]));
        assert!(both.contains(&Sleep) && both.contains(&OpenInSplit));
    }

    #[test]
    fn favourite_tab_offers_remove_not_add() {
        use ResultAction::*;
        let mut env = Env::new();
        let id = env.tab("https://fav.test/", "Favourite thing");
        let space = env.c.borrow().current_space();
        env.c
            .borrow_mut()
            .set_parent(id, Parent::Favorites { space_id: space })
            .unwrap();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("favourite");
        let g = group_of(&v, GroupKind::Saved);
        let a = s.actions_for(&ResultRef::Group(g, 0), &HashSet::new());
        assert!(a.contains(&RemoveFromFavourites) && !a.contains(&AddToFavourites));
    }

    #[test]
    fn close_tab_action_closes_via_controller() {
        let mut env = Env::new();
        let id = env.tab("https://bye.test/", "Goodbye");
        let mut s = env.session(BarMode::NewTab, false);
        s.set_query("goodbye");
        let r = s.perform(
            ResultAction::CloseTab,
            &ResultRef::Top,
            &mut env.c.borrow_mut(),
            &mut NoRuntime,
        );
        assert_eq!(r, ActionResult::Done);
        assert!(env.c.borrow().tree().item(id).is_none());
    }

    #[test]
    fn open_in_new_space_creates_space_and_tab() {
        let env = Env::new();
        env.visit("https://far.test/page", "Far away", 5);
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("far");
        // The lone strong host match leads as the top hit.
        assert!(matches!(v.ranking.top, Some(TopRow::Tab(_))));

        let spaces = env.c.borrow().tree().ordered_spaces().len();
        let r = s.perform(
            ResultAction::OpenInNewSpace,
            &ResultRef::Top,
            &mut env.c.borrow_mut(),
            &mut NoRuntime,
        );
        assert_eq!(r, ActionResult::Done);
        assert_eq!(env.c.borrow().tree().ordered_spaces().len(), spaces + 1);
        let c = env.c.borrow();
        let sel = c.tree().item(c.selected().unwrap()).unwrap();
        assert_eq!(sel.url().unwrap().as_str(), "https://far.test/page");
    }

    #[test]
    fn delete_from_history_removes_row_and_page_text() {
        let env = Env::new();
        env.visit("https://gone.test/", "Gone page", 5);
        let rec = PageRecorder::new(env.svc.clone());
        rec.on_page_text(
            &Url::parse("https://gone.test/").unwrap(),
            "Gone page",
            "vanishing words".into(),
            6,
            false,
        );
        env.svc.sync();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("gone");
        // The lone strong host match leads as the top hit.
        assert!(matches!(v.ranking.top, Some(TopRow::Tab(_))));

        let r = s.perform(
            ResultAction::DeleteFromHistory,
            &ResultRef::Top,
            &mut env.c.borrow_mut(),
            &mut NoRuntime,
        );
        assert_eq!(r, ActionResult::Done);
        assert!(env.svc.db().borrow().recent(10, 0).unwrap().is_empty());
        assert!(
            env.svc
                .db()
                .borrow()
                .search_page_text("vanishing", 5)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn copy_link_returns_url() {
        let env = Env::new();
        env.visit("https://copy.test/x", "Copy me", 5);
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("copy");
        // The lone strong host match leads as the top hit.
        assert!(matches!(v.ranking.top, Some(TopRow::Tab(_))));

        let r = s.perform(
            ResultAction::CopyLink,
            &ResultRef::Top,
            &mut env.c.borrow_mut(),
            &mut NoRuntime,
        );
        assert_eq!(r, ActionResult::Copy("https://copy.test/x".into()));
    }

    #[test]
    fn settings_toggle_only_for_bool() {
        let env = Env::new();
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("font");
        let g = group_of(&v, GroupKind::Settings);
        assert_eq!(
            s.accept(&ResultRef::Group(g, 0), "font", false),
            BarOutcome::Nothing
        );
        let v = s.set_query("sound");
        let g = group_of(&v, GroupKind::Settings);
        assert_eq!(
            s.accept(&ResultRef::Group(g, 0), "sound", false),
            BarOutcome::ToggleSetting("tabs.sound")
        );
    }

    #[test]
    fn command_row_runs_and_sleep_respects_refusal() {
        let mut env = Env::new();
        env.supported.insert("new-space");
        let id = env.tab("https://zzz.test/", "Snooze");
        let mut s = env.session(BarMode::NewTab, false);
        let v = s.set_query("new space");
        let g = group_of(&v, GroupKind::Commands);
        assert_eq!(
            s.accept(&ResultRef::Group(g, 0), "new space", false),
            BarOutcome::RunCommand("new-space")
        );
        s.set_query("snooze");
        let r = s.perform(
            ResultAction::Sleep,
            &ResultRef::Top,
            &mut env.c.borrow_mut(),
            &mut NoRuntime,
        );
        assert_eq!(r, ActionResult::Declined);
        let mut rt = Asleep(HashSet::new());
        let r = s.perform(
            ResultAction::Sleep,
            &ResultRef::Top,
            &mut env.c.borrow_mut(),
            &mut rt,
        );
        assert_eq!(r, ActionResult::Done);
        assert!(rt.is_asleep(id));
    }

    #[test]
    fn lookup_prefix_gives_the_query() {
        assert_eq!(
            lookup_query("Look it up: how tides work").as_deref(),
            Some("how tides work")
        );
        assert_eq!(lookup_query("  LOOK IT UP:x ").as_deref(), Some("x"));
        assert_eq!(lookup_query("look it up:   "), None);
        assert_eq!(lookup_query("look it up how"), None);
        assert_eq!(lookup_query("look"), None);
        // A multi-byte character at the prefix length must not panic.
        assert_eq!(lookup_query("look it u\u{e9}:x"), None);
    }
}
