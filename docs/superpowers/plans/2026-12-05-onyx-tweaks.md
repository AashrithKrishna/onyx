# Onyx tweaks Implementation Plan: Boosts, Zap, routing, site tweaks

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** A pure-Rust `onyx-tweaks` crate that decides, for a URL and the user's settings, which scripts and styles the app injects (Boosts, Zap, YouTube, SponsorBlock, Reddit, Facebook, social media save), plus Boost storage, a Boost file format and site routing rules. The app only has to inject what the crate returns.

**Architecture:**
- **No webview types.** Output is `Injection { id, kind, world, time, main_frame_only, source }`. `onyx-app-mac` maps each to a `WKUserScript` / content world. Nook did this inline in Swift.
- **Boost** = Nook's fields (host, CSS, script, zaps, tint, dark page, font, case, brightness, contrast) + Zen's editor controls (size, saturation, invert, shuffle, focus, dissolve on zap, disable on anonymous content). Zen's *invert* is Nook's `dark_page`; one field, serde alias `smartInvert`.
- **JS is copied as-is** from `NookTweaks/Resources` (plus `facebook-feed-prune.js` from NookBlocker, and the Reddit script and Zap picker extracted from their Swift raw strings) into `crates/onyx-tweaks/resources/`, included with `include_str!`.
- **Network** only through a `Fetcher` trait (SponsorBlock). `UreqFetcher` is the real one; tests use a canned fetcher.
- **Persistence** goes through `onyx_store::atomic::write`.

**Tech Stack:** serde/serde_json, uuid, url, thiserror, sha2, ureq 3 (native-tls), onyx-core (`Date`, `now`), onyx-store (atomic write), tempfile (dev).

**Spec:** technical-plan.md §1 `tweaks`, §5b Tweaks and Boosts; plan.md §2 Websites, step 13b. Swift: `Packages/NookTweaks`, `NookSettings/{Boost,SiteRoutingRule,SponsorBlockCategory}.swift`. Zen 1.25b: `src/zen/boosts/*`.

## Global Constraints

- Step 0-2 constraints hold (CLAUDE.md). Pure Rust, passes `cargo check -p onyx-tweaks --target x86_64-pc-windows-msvc`.
- Limits: `MAX_CSS_BYTES = MAX_SCRIPT_BYTES = 64 * 1024`, `MAX_BOOSTS = 200`, import file `2 MiB`.
- A Boost script is off by default and forced off on import. Imported CSS loses `@import`, `url(` and backslashes. Zap selectors containing `{ } ; \ ## #@# #?#` or `player-ads` are dropped (YouTube ad-block bait).
- Tests never touch the network. Fake keys only. Fixtures are synthetic.
- Boosts with `disable_on_anonymous` never apply in private windows; SponsorBlock never reports from private pages.

## Review Focus

1. **Hostile Boost files.** Import cannot smuggle a network load via CSS, enable a script, or exceed limits. Test in Task 2.
2. **Boost CSS never breaks pages:** no filter on `html` itself, user CSS last, bait selectors never emitted. Task 1.
3. **Routing precedence:** longest domain, then longest path prefix; subdomains match, lookalikes (`notexample.com`) do not. Task 3.
4. **SponsorBlock third-party data:** out-of-range or NaN segments filtered; only a 4-char hash prefix leaves the machine; 404 and errors give no segments. Task 4.
5. **Store corruption:** one bad Boost on disk drops only itself; a missing file is an empty store. Task 2.

## File structure

```
crates/onyx-tweaks/
  Cargo.toml
  resources/*.js
  src/{lib.rs, resources.rs, boost.rs, store.rs, bundle.rs, routing.rs,
       sponsorblock.rs, sites.rs, tweakset.rs}
```

---

### Task 1: Boost model, CSS, script, Zap (`boost.rs`, `resources.rs`)

**Interfaces:**
- Produces:
  - `pub struct Boost { id: Uuid, name, host, include_subdomains, is_enabled, brightness, contrast, saturation, tint, tint_strength, dark_page, font_family, font_scale, size, text_case: TextCase, css, zaps: Vec<String>, focus: Vec<String>, dissolve_on_zap: bool, disable_on_anonymous: bool, script, script_enabled, updated: Date }`, camelCase, every field `#[serde(default)]`.
  - `Boost::new(host) -> Boost`, `Boost::normalize_host(&str) -> String`, `matches(&self, &Url) -> bool`, `applies(&self, &Url, private: bool) -> bool`, `shuffle(&mut self, seed: u64)`, `reset_visuals(&mut self)`, `validate(&self) -> Result<(), BoostError>`.
  - `boost_to_css(&Boost) -> String`, `boost_to_script(&Boost) -> Option<String>` (None unless enabled, non-empty, wrapped in try/catch).
  - `css_for(&Url, &[Boost], private) -> String`, `zap_rules(&[Boost]) -> BTreeMap<String, Vec<String>>`, `zap_filter_lines(&[Boost]) -> Vec<String>`, `is_allowed_zap(&str) -> bool`, `remove_bait_rules`.
  - `resources::{YOUTUBE_TWEAKS, YOUTUBE_SPONSORBLOCK, SOCIAL_IMAGE_DOWNLOAD, SOCIAL_VIDEO_SOURCE, FACEBOOK_FEED_PRUNE, REDDIT_TWEAKS, ZAP_PICKER}`.

- [ ] **Step 1:** Create the crate, copy the JS, write failing tests in `boost.rs`:
  - `normalize_host_strips_scheme_www_path`; `normalize_host_rejects_bare_tld_and_wildcards` (`"com"`, `"*.com"` → `""`).
  - `matches_subdomains_only_when_enabled`; `lookalike_host_does_not_match`; `non_http_never_matches`.
  - `css_has_backdrop_layer_for_brightness_contrast_saturation_invert` and `css_never_puts_filter_on_html_root`.
  - `css_orders_user_css_last`; `css_text_case_font_size_rules`; `css_size_uses_zoom`.
  - `focus_css_hides_everything_but_selectors` (contains `:not(:has(`).
  - `zap_with_braces_or_player_ads_is_dropped`; `zap_filter_lines_are_host_hash_hash_selector`; disabled boosts give none.
  - `bait_css_rules_removed`.
  - `anonymous_boost_does_not_apply_in_private`.
  - `shuffle_is_deterministic_per_seed_and_yields_valid_hex`.
  - `script_none_until_enabled`; `script_wraps_in_try_catch`.
  - `serde_missing_fields_use_defaults`; `serde_round_trip_equal`; `validate_rejects_oversize_css_and_script`.
- [ ] **Step 2:** `cargo test -p onyx-tweaks` FAILS. **Step 3:** Implement (Nook's `compiledCSS` ported, Zen controls added). **Step 4:** PASS + Windows check.
- [ ] **Step 5:** Commit `feat(tweaks): Boost model with Zen controls, CSS, script and Zap rules`.

### Task 2: BoostStore and file format (`store.rs`, `bundle.rs`)

**Interfaces:**
- `BoostStore::open(path: PathBuf) -> BoostStore` (loads lossy), `boosts() -> &[Boost]`, `add(Boost) -> Result<(), BoostError>` (limit 200), `update`, `remove(Uuid)`, `save(&self) -> io::Result<()>`.
- `bundle::export(&[Boost]) -> String` (`{"format":"onyx-boosts","version":1,"boosts":[...]}`, pretty, sorted), `bundle::import(&[u8]) -> Result<Vec<Boost>, BundleError>`, `BundleError` via thiserror.

- [ ] **Step 1:** Failing tests (tempfile):
  - `missing_file_is_empty_store`; `save_then_open_round_trips`; `one_corrupt_boost_drops_only_itself`; `garbage_file_is_empty_store_and_is_not_overwritten_until_save`; `add_refuses_201st_boost`; `accepts_bare_array_file` (Nook's shape).
  - `export_import_round_trip_keeps_visuals_zaps_focus`; `import_forces_scripts_off_and_new_ids`; `import_strips_url_and_import_from_css`; `import_filters_bad_zaps`; `import_rejects_bad_host`, `newer_version`, `over_2mib`, `over_200_boosts`, `not_a_boost_file`.
- [ ] **Step 2-4:** FAIL, implement, PASS. **Step 5:** Commit `feat(tweaks): BoostStore and versioned Boost files`.

### Task 3: Site routing (`routing.rs`)

**Interfaces:** `RoutingRule { id, domain, path_prefix: Option<String>, target_space_id: Uuid, is_enabled }` (+ `RoutingRule::new` normalising domain), `RoutingTable { rules }`, `route(&self, &Url) -> Option<Uuid>`, `best(&self, &Url) -> Option<&RoutingRule>`, `drop_dead_targets(&mut self, live: &HashSet<Uuid>) -> bool`.

- [ ] **Step 1:** Failing tests: `exact_and_subdomain_match`; `lookalike_domain_no_match`; `longest_domain_wins`; `longest_path_prefix_wins_on_equal_domain`; `disabled_rule_ignored`; `path_prefix_must_match`; `domain_normalised_from_url_text`; `drop_dead_targets_removes_rules_for_gone_spaces`; `serde_matches_nook_keys` (`targetSpaceId`, `pathPrefix`).
- [ ] **Step 2-4**, **Step 5:** Commit `feat(tweaks): site routing rules`.

### Task 4: SponsorBlock (`sponsorblock.rs`)

**Interfaces:** `Category` (10 variants, `as_str`, `color`, `default_option`), `SkipOption {Auto, Manual, Disabled}`, `default_category_options() -> BTreeMap<String,String>`, `Segment`, `Fetcher` trait (`get(&str) -> Result<Response, FetchError>`, `post`), `UreqFetcher`, `SponsorBlock<F>::new(F)`, `fetch_segments(&mut self, video_id, options, now_secs) -> Vec<Segment>`, `deliver_js(&[Segment], options) -> String`, `report_viewed(&self, uuid, private, enabled)`, `is_youtube_host(&str)`, `video_id_from_url(&Url) -> Option<String>`.

- [ ] **Step 1:** Failing tests with a canned `Fetcher` that records URLs:
  - `request_uses_four_char_sha256_prefix_and_enabled_categories_only` (the video id never appears in the URL).
  - `matches_video_by_id_and_filters_to_skip_and_mute_sorted`.
  - `invalid_segments_filtered` (negative start, end <= start, end >= 86400, wrong length).
  - `not_found_is_cached_empty`; `server_error_returns_empty_not_cached`; `cache_hit_within_ttl_makes_no_second_request`; `cache_expires_after_one_hour`; `all_categories_disabled_makes_no_request`.
  - `report_viewed_skipped_when_private_or_disabled`.
  - `deliver_js_calls_receive_segments`; `youtube_hosts`; `video_id_from_watch_shorts_embed_and_youtu_be`.
- [ ] **Step 2-4**, **Step 5:** Commit `feat(tweaks): SponsorBlock client behind an injected fetcher`.

### Task 5: Site tweaks (`sites.rs`)

**Interfaces:** `YouTubeSettings { hide_shorts, hidden_home_sections: Vec<HomeSection>, videos_per_row: u8, frame_thumbnails, no_hover_preview }`, `youtube_script(&YouTubeSettings) -> Option<String>`, `youtube_css`, `reddit_hot_url(&Url, bool) -> Option<Url>`, `reddit_script()`, `facebook_script(reels, suggested) -> Option<String>`, `social_scripts(&Url, sites: &[String]) -> Option<(String, String)>`.

- [ ] **Step 1:** Failing tests: `shorts_selectors_one_rule_each`; `home_section_rules_scoped_to_home_browse`; `filter_chips_adds_masthead_fix`; `videos_per_row_only_in_3_to_8`; `no_script_when_nothing_enabled`; `script_embeds_config_json_after_resource`; `reddit_hot_url_for_subreddit_and_custom_feed_only` (not `/r/x/comments/..`, not other hosts, not when off); `facebook_flags_in_script_and_none_when_both_off`; `social_matches_host_and_subdomains_only`, `social_sites_trimmed_lowercased_and_json_escaped`.
- [ ] **Step 2-4**, **Step 5:** Commit `feat(tweaks): YouTube, Reddit, Facebook and social save scripts`.

### Task 6: TweakSet (`tweakset.rs`)

**Interfaces:** `Injection { id: String, kind: Kind {Script, Style}, world: World {Page, Isolated(&'static str)}, time: Time {DocumentStart, DocumentEnd}, main_frame_only, source }`, `TweakSettings { youtube, sponsorblock_enabled, reddit_sort_hot, facebook_hide_reels, facebook_hide_suggested, media_download_sites, boosts }` (Default; serde), `TweakSet { injections, redirect: Option<Url> }` (zap lines come from `boost::zap_filter_lines`), `tweaks_for(&Url, &TweakSettings, private: bool) -> TweakSet`.

- [ ] **Step 1:** Failing tests: `youtube_page_gets_youtube_and_sponsorblock_not_reddit`; `sponsorblock_off_means_no_injection`; `reddit_page_gets_script_and_redirect`; `unrelated_site_gets_only_matching_boost_style`; `boost_script_only_when_enabled_in_own_world_at_end`; `private_window_skips_anonymous_disabled_boost`; `ids_are_unique_and_stable`; `non_http_url_gets_nothing`.
- [ ] **Step 2-4:** PASS plus fmt, clippy `-D warnings`, Windows check. **Step 5:** Commit `feat(tweaks): TweakSet`.
