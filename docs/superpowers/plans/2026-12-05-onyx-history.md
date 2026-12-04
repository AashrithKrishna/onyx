# onyx-history Implementation Plan: command-bar data, ranking and search

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A pure-Rust crate that owns everything the command bar needs besides drawing: the SQLite history and page-text store, the ranker that orders results from every source, a results learner, site search (Tab-to-search) and the search-engine list. Local results cost under 16 ms per keystroke, measured on 50k synthetic history rows.

**Architecture:**
- **`HistoryDb`** wraps one rusqlite connection (bundled SQLite with FTS5). Schema versions use `PRAGMA user_version`. Every row carries a profile id. Every write takes `private: bool` and returns early when it is true, so nothing from a private tab can reach the file.
- **`Ranker`** is pure. It takes the query, candidates the caller already holds in memory (tabs, favourites, pinned, commands, settings), candidates from the DB (history, page-text hits), an optional search suggestion list, and learner scores. It returns ordered groups. It never touches the DB.
- **Learner** lives in the same DB file (`learner` table). It ports Zen's `ZenUBResultsLearner` (chosen +1, capped at +5; shown but not chosen −1, floored at −5) and keys it by query prefix, with exponential decay.
- **Autofill** ports Nook's `AutofillRanking` (host totals, `bestHost`) and builds its host index from the DB on demand.
- **Site search and engines** are plain data plus matching. Suggestions use an injected `Fetch` trait, so tests never touch the network.

**Tech Stack:** Rust, rusqlite 0.43 (`bundled`), serde / serde_json, thiserror 2, url 2, percent-encoding 2, ureq 3 (only in `UreqFetch`).

**Spec:**
- `/Users/aashrith/Personal/browser-plan/technical-plan.md` §2 "Command bar", §3 "Memory caps in `store`", §1 "Private-mode invariant".
- `plan.md` §3 "The search bar".
- **Swift to port** (`/Users/aashrith/Personal/nook/`): `Packages/NookWeb/Sources/NookWeb/{HistoryManager,HistoryEntity,HistoryTextIndex,AutofillRanking,SearchManager,SearchUtils}.swift`, `Packages/NookSettings/Sources/NookSettings/SiteSearch.swift`, `SearchProvider` in `SettingsValueTypes.swift`.
- **Zen:** `src/zen/urlbar/ZenUBResultsLearner.sys.mjs` at tag `1.25b`.

## Global Constraints

- The crate is pure Rust. No objc2. It must pass `cargo check -p onyx-history --target x86_64-pc-windows-msvc`. On a Mac without MSVC headers the bundled SQLite and `ring` C builds cannot compile for that target, so run the check with a stub `CC`/`AR` for that target (the sandbox script in the report). Our own Rust is still fully type-checked.
- **Private-mode invariant.** `record_visit`, `record_page_text` and `record_choice` take `private: bool`. When true they return `Ok(false)` before touching the connection. A test reads the DB afterwards and asserts zero rows.
- **Memory caps.** `PRAGMA cache_size=-2000; PRAGMA mmap_size=0;` on every connection. Page text is cut to 50 KB per page on a char boundary. The DB opens after the first frame, so `open` is cheap and lazy work stays out of it.
- **Retention.** 100 days (`RETENTION_DAYS`), as in Nook. `prune` also removes page text and learner rows that lost their history row or are older than the cutoff.
- **Privacy of tests.** Fixtures are synthetic (`example.test` hosts, generated titles). No real profile data. Fake keys only.
- **No network in tests.** `Fetch` is injected. `UreqFetch` is not exercised by tests.
- **Time** is passed in as `i64` Unix seconds (`now`), never read inside ranking or DB logic, so tests are deterministic.
- Values copied from Nook: history search scans at most 5000 most recent rows, every word must appear in title or URL, autofill needs ≥2 chars, no space, no `/`, `min_visits = 2`, autofill index covers the 10 000 most visited rows, results caps (tabs 3, history 3, page text 3, suggestions 5); history scan 2500 newest rows (Nook: 5000, halved to hold the budget).

## Review Focus

1. **Private flag.** No private visit, page text or learner choice reaches the DB, including through `import_visits` and `record_choice`. Test in Task 2 and Task 4.
2. **FTS stays consistent.** Deleting a history row, pruning, or clearing a range never leaves page text or learner rows behind, and queries with FTS operators or quotes cannot reach the FTS parser. Test in Task 3.
3. **Ranking is stable and bounded.** Same input gives the same order. Typed-prefix open tabs lead. Duplicates by URL across groups are dropped. A learned winner rises but never above an exact typed row. Test in Task 5.
4. **Latency.** 50k rows: history search, autofill and a full rank stay under 16 ms per keystroke. The benchmark test asserts it. Task 7.
5. **Schema upgrades.** An older `user_version` migrates forward, a newer one refuses to open instead of corrupting. Test in Task 2.

---

## File structure

```
crates/onyx-history/
  Cargo.toml
  src/lib.rs          re-exports, Error
  src/engines.rs      SearchEngine, EngineList, fill_template
  src/site_search.rs  SiteSearchEntry, SiteSearchRegistry
  src/url_utils.rs    normalize_url, is_likely_url, typed_starts_tab, host_of
  src/db.rs           HistoryDb: schema, visits, search, prune, clear
  src/page_text.rs    FTS5 methods (impl HistoryDb)
  src/learner.rs      Learner methods (impl HistoryDb), LearnerScores
  src/autofill.rs     HostStat, best_host, aggregate
  src/ranker.rs       Candidate, Source, Group, Ranker
  src/suggest.rs      Fetch, UreqFetch, google_suggest_url, parse_suggestions
  tests/bench.rs      50k-row latency
```

---

### Task 1: Engines, site search and URL helpers (pure data)

**Files:** Create `engines.rs`, `site_search.rs`, `url_utils.rs`; modify `lib.rs`.

**Interfaces:**
```rust
pub enum SearchEngine { Google, DuckDuckGo, Bing, Brave, Yahoo, Perplexity, Unduck, Ecosia, Kagi }
impl SearchEngine { pub const ALL: [SearchEngine; 9]; pub fn id(self)->&'static str; pub fn name(self)->&'static str; pub fn template(self)->&'static str; }
pub struct CustomEngine { pub id: String, pub name: String, pub template: String }
pub struct EngineList { pub custom: Vec<CustomEngine> }
impl EngineList { pub fn template(&self, id: &str) -> Option<String>; pub fn search_url(&self, id: &str, query: &str) -> Option<String>; }
pub fn fill_template(template: &str, query: &str) -> String   // {query} or Nook's %@, percent-encoded
pub struct SiteSearchEntry { pub name, domain, template, color_hex: String, pub keywords: Vec<String> }
pub struct SiteSearchRegistry { pub entries: Vec<SiteSearchEntry> }
impl SiteSearchRegistry { pub fn with_defaults() -> Self; pub fn matching(&self, typed: &str) -> Option<&SiteSearchEntry>; }
impl SiteSearchEntry { pub fn search_url(&self, query: &str) -> Option<String>; pub fn matches(&self, prefix: &str) -> bool; }
pub fn normalize_url(input: &str, query_template: &str) -> String;
pub fn is_likely_url(text: &str) -> bool;
pub fn typed_starts_tab(typed: &str, title: &str, url: &str) -> bool;
```

- [ ] Write failing tests in each module, then implement:
  - `engines::nine_builtins_in_nook_order`, `fill_template_encodes_space_and_ampersand`, `fill_template_ignores_percent_d_in_template` (a stray `%d` must not be interpreted), `custom_engine_resolves_by_id`, `unknown_engine_is_none`.
  - `site_search::defaults_match_nook_list` (14 entries, YouTube first), `matches_name_domain_and_keyword_prefix` (`yt`, `you`, `youtube.c`), `search_url_encodes_query`, `empty_text_never_matches`.
  - `url_utils::` Nook's own cases: `https://x` passes through, `localhost:3000` gets `http://`, `192.168.1.140:8080/p` gets `http://`, `example.test` gets `https://`, `3.14`, `what.`, `asp.net core` are searches, `typed_starts_tab` strips `www.` and matches titles case- and diacritic-insensitively (ASCII fold only; noted).
- [ ] `cargo test -p onyx-history`, commit.

---

### Task 2: `HistoryDb` core: schema, visits, search, prune, clear

**Files:** Create `db.rs`; modify `lib.rs`.

**Interfaces:**
```rust
pub const RETENTION_DAYS: i64 = 100;
pub const SCHEMA_VERSION: i32 = 1;
pub struct Visit<'a> { pub url: &'a str, pub title: &'a str, pub at: i64 }
pub struct HistoryRow { pub id: i64, pub url: String, pub title: String, pub visit_count: u32, pub first_visit: i64, pub last_visit: i64 }
pub struct HistoryDb { /* Connection, profile: String */ }
impl HistoryDb {
    pub fn open(path: &Path, profile: &str) -> Result<Self>;
    pub fn open_in_memory(profile: &str) -> Result<Self>;
    pub fn record_visit(&mut self, v: &Visit, private: bool) -> Result<bool>;
    pub fn import_visits(&mut self, vs: &[Visit], private: bool) -> Result<usize>;
    pub fn recent(&self, limit: usize, offset: usize) -> Result<Vec<HistoryRow>>;
    pub fn search_history(&self, query: &str, limit: usize) -> Result<Vec<HistoryRow>>;
    pub fn delete_url(&mut self, url: &str) -> Result<()>;
    pub fn prune(&mut self, older_than_days: i64, now: i64) -> Result<usize>;
    pub fn clear_range(&mut self, from: i64, to: i64) -> Result<usize>;
}
```
Behaviour: only `http`/`https` URLs are stored. A repeat visit increments `visit_count` and moves `last_visit` forward only (an imported older visit never moves it back; first visit keeps the minimum). Empty titles fall back to the host. `search_history` follows Nook: scan the newest 5000 rows, every whitespace-separated word must be a case-insensitive substring of title or URL, newest first. LIKE wildcards in the query are escaped.

- [ ] Tests first:
  - `pragmas_set` (`cache_size` −2000, `mmap_size` 0), `fresh_db_has_user_version_1`, `newer_user_version_refuses_to_open`, `v0_db_migrates_to_v1` (create a file with `user_version` 0 and an old shape).
  - `private_visit_writes_nothing` (returns `Ok(false)`, row count 0), `import_visits_private_writes_nothing`.
  - `repeat_visit_increments_and_older_import_does_not_move_last_visit`, `non_http_urls_ignored`, `empty_title_falls_back_to_host`.
  - `profiles_are_isolated` (two `HistoryDb` on one file, same URL, separate counts).
  - `search_requires_every_word`, `search_escapes_like_wildcards` (`100%` and `_`), `search_newest_first`.
  - `prune_drops_rows_older_than_cutoff`, `clear_range_is_half_open_from_inclusive_to_exclusive`.
- [ ] Implement, commit.

---

### Task 3: Page text (FTS5) and autofill index

**Files:** Create `page_text.rs`, `autofill.rs`.

**Interfaces:**
```rust
pub const PAGE_TEXT_CAP: usize = 50 * 1024;
pub struct PageMatch { pub url: String, pub title: String, pub snippet: String }
impl HistoryDb {
    pub fn record_page_text(&mut self, url: &str, title: &str, body: &str, at: i64, private: bool) -> Result<bool>;
    pub fn search_page_text(&self, query: &str, limit: usize) -> Result<Vec<PageMatch>>;
    pub fn host_stats(&self) -> Result<HashMap<String, HostStat>>;       // top 10 000 rows by visit_count
    pub fn autofill_host(&self, prefix: &str, min_visits: u32) -> Result<Option<String>>;
}
pub struct HostStat { pub visits: u32, pub last_visited: i64 }
pub fn is_usable(prefix: &str) -> bool;
pub fn host_for(url: &str) -> Option<String>;         // lowercase, no www.
pub fn aggregate(rows: &[(String, u32, i64)]) -> HashMap<String, HostStat>;
pub fn best_host(hosts: &HashMap<String, HostStat>, prefix: &str, min_visits: u32) -> Option<String>;
```
Page text only stores for URLs that have a history row, `http`/`https`, and replaces the previous text. FTS5 is external-content over `pages` with the three triggers Nook uses, tokenizer `unicode61 remove_diacritics 2`, and `secure_delete` on. Each query word becomes a quoted prefix term with `"` doubled.

- [ ] Tests first:
  - `body_is_cut_to_50kb_on_char_boundary` (body of multi-byte chars, stored length ≤ cap, valid UTF-8).
  - `fts_operators_in_query_are_literal` (`AND`, `"`, `*`, `NEAR(`, `-` cannot error or inject).
  - `search_matches_all_words_as_prefixes_and_ranks_title_hits`, `diacritics_fold`.
  - `private_page_text_writes_nothing`.
  - `deleting_history_row_removes_its_page_text`, `prune_and_clear_range_remove_orphaned_text` (Review Focus 2), `fts_index_integrity_check_passes_after_churn` (`INSERT INTO page_fts(page_fts) VALUES('integrity-check')`).
  - Autofill, ported from Nook's cases: `bestHost sums visits across a host`, `root visited twice beats deep page visited twice`, `tie breaks on recency`, `short or spaced or slashed prefix unusable`, `below min_visits is none`, `www dropped`.
- [ ] Implement, commit.

---

### Task 4: Results learner

**Files:** Create `learner.rs`.

**Interfaces:**
```rust
pub const PRIORITIZE_MAX: f64 = 5.0;
pub const DEPRIORITIZE_MAX: f64 = -5.0;
pub const HALF_LIFE_DAYS: f64 = 30.0;
pub struct LearnerScores(pub HashMap<String, f64>);       // result id -> decayed score
impl LearnerScores { pub fn get(&self, id: &str) -> f64; }
impl HistoryDb {
    pub fn record_choice(&mut self, query: &str, chosen: &str, shown: &[&str], now: i64, private: bool) -> Result<bool>;
    pub fn learner_scores(&self, query: &str, now: i64) -> Result<LearnerScores>;
}
```
Behaviour: the query is lower-cased, trimmed, and cut to 32 chars. Choosing adds +1 (cap +5). Each other shown result that has no score gets −1, one that has a score moves one step toward −5 (Zen's rule). A row that decays to |score| < 0.05 is deleted. `learner_scores` returns, per result id, the decayed score of rows whose stored query equals the typed one (weight 1.0) or is a proper prefix of it or starts with it (weight 0.5), summed and clamped to ±5.

- [ ] Tests first: `choice_increments_and_caps_at_five`, `shown_but_unchosen_goes_negative_and_floors`, `decay_halves_after_30_days`, `decayed_to_nothing_row_is_deleted`, `prefix_lookup_weights_half`, `private_choice_writes_nothing`, `empty_query_is_ignored`, `prune_removes_old_learner_rows`.
- [ ] Implement, commit.

---

### Task 5: Ranker

**Files:** Create `ranker.rs`.

**Interfaces:**
```rust
pub enum Source { OpenTab, Favourite, Pinned, Command, Setting, History, PageText, Suggestion }
pub struct Candidate { pub id: String, pub source: Source, pub title: String, pub url: Option<String>, pub visit_count: u32, pub last_visit: i64 }
pub enum GroupKind { Top, OpenTabs, Saved, Commands, Settings, History, PageText, Suggestions }
pub struct Ranked { pub candidate: Candidate, pub score: f64 }
pub struct Group { pub kind: GroupKind, pub results: Vec<Ranked> }
pub enum TopRow { Autofill(String), Tab(Candidate), Url(String), Search(String), SiteSearch(String) }
pub struct Ranking { pub top: Option<TopRow>, pub groups: Vec<Group> }
pub struct RankInput<'a> { pub query: &'a str, pub candidates: &'a [Candidate], pub autofill_host: Option<&'a str>, pub learner: &'a LearnerScores, pub site_search: Option<&'a SiteSearchEntry>, pub now: i64 }
pub struct Ranker { pub limits: Limits }
impl Ranker { pub fn rank(&self, input: &RankInput) -> Ranking; }
```
Rules, from Nook's `SearchManager.compose`, `typedStartsTab` and Zen's learner:
- Top row: an open tab whose host or title starts with the typed text leads (Return switches to it); else the autofill host if it still prefixes the typed text; else a URL row if `is_likely_url`, else a search row. An active site-search match is its own top row.
- A match needs every word in title or URL. Score = match quality (host/title prefix 3, word prefix 2, substring 1) + learner score × 1.5 + a recency/visit term for History (`ln(1+visits)` + a decaying recency bonus, both small enough that quality dominates). Order inside a group by score, then newer, then id, so the output is deterministic.
- Group order: Top, OpenTabs, Saved (favourites then pinned), Commands, Settings, History, PageText, Suggestions. Empty groups are dropped. Caps from `Limits` (defaults: tabs 3, saved 3, commands 5, settings 3, history 3, page text 3, suggestions 5).
- A URL that already appears in an earlier group is dropped from later ones (Nook's dedupe), and so is the tab already used as the top row.
- Empty query: open tabs only, newest first (Nook's `showOpenTabs`).

- [ ] Tests first: `typed_prefix_tab_leads`, `autofill_row_when_host_prefixes_typed`, `url_row_vs_search_row`, `all_words_required`, `history_dedupes_against_open_tab`, `learned_result_outranks_equal_match` and `learned_result_never_beats_top_row`, `negative_learner_sinks_result`, `group_order_and_caps`, `empty_groups_dropped`, `deterministic_on_ties`, `empty_query_lists_tabs_only`, `site_search_top_row`, `no_panic_on_unicode_and_empty_title`.
- [ ] Implement, commit.

---

### Task 6: Search suggestions with an injected fetcher

**Files:** Create `suggest.rs`.

**Interfaces:**
```rust
pub trait Fetch { fn get(&self, url: &str) -> Result<String, FetchError>; }
pub struct UreqFetch { pub timeout: Duration }
pub fn google_suggest_url(query: &str) -> String;
pub fn parse_suggestions(body: &str, max: usize) -> Vec<String>;
pub fn suggestions(f: &dyn Fetch, query: &str, max: usize) -> Vec<String>;   // empty on error, URL-like input, or private
```
- Input that `is_likely_url` is never sent (Nook: a complete URL must not reach the provider). Errors and bad JSON return `[]`.

- [ ] Tests first: `url_like_query_is_not_fetched` (fetcher panics if called), `parses_google_array_shape`, `bad_json_is_empty`, `fetch_error_is_empty`, `max_respected`, `query_is_encoded`.
- [ ] Implement, commit.

---

### Task 7: Benchmark and final gates

**Files:** Create `tests/bench.rs`.

- [ ] `local_query_under_16ms_on_50k_rows`: build an on-disk DB (temp dir) with 50 000 synthetic rows (`https://hostNNN.example.test/pathMMM`, title `Synthetic page NNN topic`). Warm once, then time 200 keystrokes of a growing query: `search_history`, `autofill_host` (index built once), page-text FTS, and `Ranker::rank` over a 300-item in-memory set. Assert the p95 of the synchronous per-keystroke path (history, autofill, learner, rank; FTS timed apart as it runs off-thread) < 16 ms and max < 32 ms, release builds only (the debug profile compiles bundled SQLite at -O0) and print p50/p95. Release is not required; the hard gate is release-only.
- [ ] `cargo fmt --check`, `cargo clippy -p onyx-history --all-targets -- -D warnings`, `cargo test -p onyx-history`, the Windows check, `cr review --agent --committed --base-commit f518834 -c CLAUDE.md`. Fix valid findings, record the rest.
