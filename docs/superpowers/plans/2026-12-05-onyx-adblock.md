# Onyx step 7 (B) Implementation Plan: `onyx-adblock`

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A pure-Rust crate that turns filter lists into WKContentRuleList JSON chunks, answers per-URL cosmetic selectors and scriptlets from a small cosmetic-only engine, strips tracking parameters, skips known redirectors, recognises OAuth flows and keeps the lists up to date. The app (engine-webkit) only compiles the chunks and injects what this crate returns.

**Architecture:**
- **`onyx-adblock`** (new, pure, no objc2). Ports NookBlocker's Swift logic and the Rust in `AdblockRustFFI/src` with the FFI layer dropped.
- **Network rules** go through `adblock::content_blocking` once per list update, then are chunked at 30,000 rules (Nook's size). Allowlisted hosts become `ignore-previous-rules` entries at the end of every chunk.
- **Cosmetic rules** the rule list cannot express (procedural filters, entity/negated-site hides, every `#@#` exception, `+js` scriptlets) live in a cosmetic-only `adblock::Engine`, serialized to a cache file and loaded lazily.
- **Navigation-time rules** (`$removeparam`, `urlskip=`) are parsed from the raw lines and applied by the app's navigation policy.
- **Updates:** `FilterListManager` with an injected `Fetch` trait (ureq in the app, canned responses in tests), ETag / Last-Modified, and a SHA-keyed compile cache.

**Tech Stack:** Rust 1.100.1; `adblock` 0.13.x (`content-blocking`, `css-validation`); serde / serde_json; sha2; regex; base64; percent-encoding; url 2; thiserror 2; ureq 3 (only in the default fetcher).

**Spec:**
- `/Users/aashrith/Personal/browser-plan/technical-plan.md`: §1 `adblock` row, §3 memory notes, §4b, §7 row 7.
- **Port from:** `nook/Packages/NookBlocker/Sources/NookBlocker/{ContentRuleListCompiler, RustContentBlockingConverter, FilterListManager, FilterPreprocessor, FilterRemovals, TrackingParamStripper, URLSkipper, OAuthDetector, AllowlistRule}.swift` and `nook/Nook/ThirdParty/AdblockRustFFI/src/{content_blocking_ffi, cosmetic_ffi, urlskip_ffi, lib}.rs`.

## Global Constraints

- Only `crates/onyx-adblock/` is created; no other crate or the root `Cargo.toml` is edited.
- Pure Rust: `cargo check -p onyx-adblock --target x86_64-pc-windows-msvc` passes.
- Tests never touch the network. Fetching goes through `trait Fetch`; tests use canned responses.
- Fixtures are synthetic (example.com, `.test` hosts). Bundled lists are the public upstream lists Nook ships, with `resources/ATTRIBUTION.md` naming each licence.
- Library errors use thiserror. No `unwrap` on input data.
- Values copied from Nook: chunk size `30_000`; update interval from `! Expires:`, default 24 h, clamped to 1 h..7 d; removeparam regex bodies ≤ 200 chars; uBO environment `{env_safari, ext_ublock}`.
- The cache key includes a converter version string, so a converter change recompiles (Nook's `converter-adblock-rust-v4` stamp).

## Review Focus

1. **A cosmetic exception or `$badfilter` must never become a global hide or block.** `#@#` lines are skipped by the converter; `$badfilter` cancels its target. Test in Task 2 (ported Nook regressions: the `svg` hide, `t.co`).
2. **A site-scoped hide that loses its sites must not hide on the whole web** (`~vipbox.pl,vipbox.*##.position-absolute`). Test in Task 2; it comes back through the cosmetic engine in Task 3.
3. **Navigation rewrites must not break sign-in.** `strip_tracking_params` and `skip_redirect` return `None` for OAuth URLs; bare `$removeparam` is refused; `urlskip` only yields http(s). Test in Task 4.
4. **A bad download never replaces a good list.** Non-UTF-8, too small or too large, non-list header: the previous file stays. 304 keeps the file and refreshes the check time. Test in Task 5.
5. **Trusted scriptlets only from trusted lists.** Test in Task 3.

---

## File structure

```
crates/onyx-adblock/
  Cargo.toml
  resources/{easylist.txt, easyprivacy.txt, adguard-url-tracking.txt, nook-filters-default.txt, nook-filter-removals.list, ATTRIBUTION.md}
  src/lib.rs          FilterList, bundled_lists(), re-exports
  src/preprocess.rs   uBO !#if directives, CRLF, removals
  src/compile.rs      convert_text, compile_rule_lists, Compiled
  src/cosmetic.rs     CosmeticEngine
  src/params.rs       TrackingParamStripper, strip_tracking_params
  src/urlskip.rs      UrlSkipper, skip_redirect
  src/oauth.rs        is_oauth_flow, is_oauth_popup, allowlist_covering
  src/manager.rs      Fetch, UreqFetcher, FilterListManager, ListSource
  tests/gate.rs       bundled-list gate: compile time, ad page, params, OAuth
  tests/memory.rs     counting allocator: cosmetic engine size
```

---

### Task 1: Crate, bundled lists and preprocessing

**Interfaces:**
- `pub struct FilterList { pub name: String, pub text: String, pub trusted: bool }`
- `pub fn bundled_lists() -> Vec<FilterList>` (embedded with `include_str!`, preprocessed, removals applied)
- `pub fn preprocess(text: &str) -> String` (CRLF → LF, `!#if` / `!#else` / `!#endif`)
- `pub fn removal_lines(file: &str) -> Vec<String>`, `pub fn apply_removals(text: &str, removals: &[String]) -> String`

- [ ] Port `FilterPreprocessorCheck.swift` / `FilterRemovalsCheck.swift` as tests: `if_safari_branch_is_kept`, `if_firefox_branch_is_dropped`, `else_toggles`, `nested_blocks`, `parenthesised_condition_drops_block`, `crlf_is_normalised`, `removals_drop_exact_lines_only`, `removals_ignore_comments`.
- [ ] `bundled_lists_load`: 4 lists, nook-filters-default is trusted, none empty.
- [ ] Fail, implement, pass. Commit `feat(adblock): crate, bundled lists, preprocessing`.

### Task 2: Content rule list compiler

**Interfaces:**
- `pub struct Compiled { pub chunks: Vec<String>, pub sha: String, pub rule_count: usize, pub skipped: usize, pub unconverted: usize }`
- `pub fn compile_rule_lists(lists: &[FilterList], allowlist: &[String]) -> Compiled`
- `pub fn rules_sha(lists: &[FilterList], allowlist: &[String]) -> String`
- `pub const CHUNK_SIZE: usize = 30_000`

- [ ] Port every test in `content_blocking_ffi.rs` (minus the FFI ones): `network_block_rule_converts`, `exception_rule_becomes_ignore_previous_rules`, `cosmetic_rule_becomes_css_display_none`, `cosmetic_domains_cover_subdomains`, `rule_that_loses_its_sites_is_not_converted`, `rule_that_keeps_a_site_still_converts`, `network_domains_are_not_double_prefixed`, `comments_and_blank_lines_are_skipped_not_counted_as_errors`, `unconvertible_lines_are_counted`, `multiple_rule_expansion_is_preserved`, `cosmetic_exception_produces_no_rule`, `cosmetic_exception_never_becomes_a_global_hide`, `badfilter_rules_are_skipped`, `badfilter_removes_the_rule_it_names`, `badfilter_leaves_other_variants_alone`, `deliberate_skips_are_counted_apart_from_failures`, `cosmetic_if_domain_reaches_subdomains`.
- [ ] New: `chunks_hold_at_most_chunk_size_rules` (65,000 synthetic rules → 3 chunks, each valid JSON), `allowlist_appends_ignore_previous_rules_to_every_chunk` (last entry of each chunk has `if-domain: ["*example.com"]`), `sha_changes_with_lists_allowlist_and_trust`, `sha_is_stable`, `empty_input_gives_no_chunks`.
- [ ] Fail, implement, pass. Commit `feat(adblock): WKContentRuleList compiler`.

### Task 3: Cosmetic-only engine

**Interfaces:**
- `pub struct CosmeticEngine`
- `CosmeticEngine::from_lists(lists: &[FilterList]) -> Self` (keeps only lines the rule list cannot express)
- `.use_resources(&mut self, resources_json: &str) -> Result<(), Error>` (uBO scriptlet resources, Nook's format)
- `.selectors_for(&self, url: &str) -> Vec<String>` (hide selectors after exceptions)
- `.procedural_for(&self, url: &str) -> Vec<String>` (procedural actions as JSON strings)
- `.scriptlets_for(&self, url: &str) -> Option<String>`
- `.serialize(&self) -> Vec<u8>`, `CosmeticEngine::deserialize(bytes: &[u8]) -> Result<Self, Error>`
- `.rule_count(&self) -> usize`

- [ ] Port `cosmetic_ffi.rs` tests: `entity_rule_applies_on_every_suffix_and_nowhere_else`, `entity_rule_with_an_excluded_host`, `hostnames_beside_an_excluded_subdomain`, `exception_cancels_the_rule_on_its_site`, `everything_else_is_left_out` (plain hostname and generic hides stay with the rule list), `procedural_filter_comes_back_as_json`, `no_rules_means_no_result`.
- [ ] Port scriptlet tests from `lib.rs`: `plain_scriptlet_runs_from_any_list`, `trusted_scriptlet_runs_from_a_trusted_list`, `trusted_scriptlet_is_refused_to_an_untrusted_list`, `unknown_scriptlet_name_injects_nothing`.
- [ ] New: `serialize_round_trip_keeps_answers`, `garbage_bytes_fail_to_deserialize`, `network_lines_are_not_kept`.
- [ ] Fail, implement, pass. Commit `feat(adblock): cosmetic-only engine`.

### Task 4: Navigation helpers

**Interfaces:**
- `pub struct TrackingParamStripper`, `::new(text: &str) -> Self`, `.strip(&self, url: &Url) -> Option<Url>`, `.rule_count()`
- `pub fn strip_tracking_params(url: &Url) -> Option<Url>` (bundled lists, built once)
- `pub struct UrlSkipper`, `::new(text: &str) -> Self`, `.target(&self, url: &Url, source: Option<&Url>) -> Option<Url>`, `.rule_count()`
- `pub fn skip_redirect(url: &Url) -> Option<Url>` (bundled lists, built once)
- `pub fn is_oauth_flow(url: &Url) -> bool`, `pub fn is_oauth_popup(url: &Url) -> bool`
- `pub fn allowlist_covering<'a>(host: &str, entries: &'a [String]) -> Option<&'a str>`

- [ ] Stripper tests: `strips_named_param`, `host_rule_only_on_its_host`, `regex_param`, `exception_keeps_param`, `exception_all_disables_rule`, `domain_and_denyallow_scoping`, `bare_removeparam_is_refused`, `inverted_and_resource_type_rules_are_ignored`, `no_query_returns_none`.
- [ ] Port `urlskip_ffi.rs` tests: `param_step`, `regex_step_keeps_its_commas_and_options_after_it`, `base64_steps`, `refuses_other_schemes_and_unknown_steps`, `bundled_meta_redirectors`.
- [ ] Port `OAuthDetectorCheck.swift` / `AllowlistRuleCheck.swift`: `known_provider_hosts`, `lookalike_host_is_not_a_provider`, `oauth_paths_and_params`, `popup_is_broader`, `allowlist_picks_longest_parent`.
- [ ] `oauth_urls_are_never_rewritten`: `strip_tracking_params` and `skip_redirect` return `None` on an OAuth URL that carries `utm_source` / `u=`.
- [ ] Fail, implement, pass. Commit `feat(adblock): removeparam, urlskip, OAuth and allowlist`.

### Task 5: Filter list manager and compile cache

**Interfaces:**
- `pub trait Fetch { fn fetch(&self, url: &str, etag: Option<&str>, last_modified: Option<&str>) -> Result<Response, Error>; }`
- `pub struct Response { pub status: u16, pub body: Vec<u8>, pub etag: Option<String>, pub last_modified: Option<String> }`
- `pub struct UreqFetcher` (30 s timeout) implementing `Fetch`
- `pub struct ListSource { pub name, pub url, pub filename, pub size_range: (usize, usize), pub trusted: bool }`, `pub fn default_sources() -> Vec<ListSource>`
- `pub struct FilterListManager { dir: PathBuf, sources: Vec<ListSource> }`
  - `new(dir, sources)`, `update(&self, fetch: &dyn Fetch, now: u64, force: bool) -> UpdateReport { changed: Vec<String>, failed: Vec<String> }`
  - `load(&self) -> Vec<FilterList>` (downloaded copy, else bundled, preprocessed, removals applied)
  - `compiled(&self, lists, allowlist) -> Compiled` (reads `<dir>/cache/<sha>.json` if present, else compiles and writes)
  - `cosmetic(&self, lists) -> CosmeticEngine` (same, `<sha>.cosmetic`)
- `pub fn update_interval(header: &str) -> u64` (seconds)

- [ ] Tests (canned fetcher): `first_update_writes_list_and_validators`, `sends_etag_and_last_modified`, `not_modified_keeps_file_and_marks_checked`, `not_due_is_not_fetched`, `force_fetches_everything`, `rejects_non_utf8_small_large_and_headerless`, `failure_keeps_previous_file`, `load_prefers_download_over_bundled`, `compile_cache_hits_on_second_call` (second call does not convert: cache file mtime unchanged and result equal), `cache_key_changes_when_a_list_changes`, `expires_header_parsing` (`4 days`, `8 hours`, missing, clamping).
- [ ] Fail, implement, pass. Commit `feat(adblock): list updates and SHA-keyed compile cache`.

### Task 6: Gate on the bundled lists

- [ ] `tests/gate.rs`:
  - `bundled_compile_produces_chunks`: chunks ≥ 1, each ≤ 30,000 entries, prints rule counts and compile time.
  - `test_page_ads_are_matched`: a synthetic test page (`https://news.example/`) with ad and tracker requests (googlesyndication, doubleclick, google-analytics, googletagmanager) and first-party content. A small test-only evaluator of the compiled JSON (url-filter regex, resource-type, load-type, if/unless-domain, ignore-previous-rules) says the ads are blocked and the content is not.
  - `tracking_params_stripped`: `utm_source`, `utm_medium`, `utm_campaign`, `fbclid`, `gclid` gone; other params stay.
  - `oauth_hosts_exempt`.
- [ ] `tests/memory.rs`: a counting global allocator measures live bytes held by `CosmeticEngine::from_lists(bundled)` and after `deserialize`; prints both and the serialized size.
- [ ] Run fmt, clippy, tests, Windows check, CodeRabbit. Write the report. Commit `test(adblock): bundled-list gate and memory measurement`.
