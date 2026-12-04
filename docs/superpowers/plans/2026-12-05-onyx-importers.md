# Onyx importers Implementation Plan: auto-import from other browsers (step 11, reader half)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** A pure-Rust crate that detects the browsers on this Mac, reads their bookmarks, history, spaces, pinned tabs, favourites, open tabs, search engine and extension ids into one `ImportBundle`, reports a dry run of per-browser counts, and merges a bundle into an `onyx_core::tree::TabTree`.

**Architecture:**
- **`model`**: `BrowserKind`, `ImportBundle`, `ImportedProfile`, `ImportedSpace`, `Node` (tab or folder tree), `HistoryEntry`, `RoutingRule`, `ImportError`.
- **`guard`**: the only code that touches foreign files. It refuses credential files by name, copies SQLite files to a temp dir, and keeps an access log tests read.
- **Readers** (one module each, all take an `Env { home }` so tests use a synthetic home): `chromium`, `arc`, `dia`, `firefox` (Firefox and Zen, with `mozlz4`), `safari`, `orion`.
- **`detect`**: finds installed browsers and the default one (`DefaultBrowser` trait, plus a LaunchServices plist reader).
- **`dry_run`**: reads everything and keeps counts only.
- **`convert`**: `merge_into(&mut TabTree, &ImportBundle, opts, now)`, idempotent.

**Tech Stack:** serde / serde_json, rusqlite (`bundled`), lz4_flex, plist, thiserror, tempfile, uuid, url, onyx-core. No network, so no ureq.

**Spec:** technical-plan.md §6, plan.md §1 "Auto-import", step 11. Port from `nook/Nook/Managers/ImportManager/{Arc,Dia,Safari,ImportManager}.swift`.

## Global Constraints

- Pure Rust: `cargo check -p onyx-importers --target x86_64-pc-windows-msvc` passes. Only edit `crates/onyx-importers`.
- **Never read** `Cookies`, `Login Data`, `Web Data`, `key4.db`, `logins.json`, `cookies.sqlite` (any case, with `-journal`, `-wal`, `-shm` suffixes). Every foreign read goes through `guard`.
- **Read-only, on copies** for SQLite. Nothing is ever written to another browser's directory.
- **Fixtures are synthetic**, built in the test with example.com URLs. The real-machine test runs only with `ONYX_REAL_IMPORT=1` and prints counts only.
- Safari without Full Disk Access gives `ImportError::NeedsFullDiskAccess`. No reader panics on malformed input: every failure is a value.
- Only `http` and `https` URLs are imported as tabs and bookmarks.

## Review Focus

1. **Credential files are never opened.** Test in Task 1 (access log over a full synthetic profile).
2. **Browser holds a lock / WAL mode.** History is read from a copy including `-wal`; the original is untouched. Task 2.
3. **Malformed or truncated input** (bad JSON, short mozLz4, bad plist, tampered size header) gives an error value, never a panic. Tasks 2-5.
4. **Idempotence and tree validity.** Merging twice adds nothing; the merged tree needs no `repair()`; folders deeper than 5 are flattened. Task 7.
5. **Arc ATC rules** that Onyx cannot express are counted as skipped, not mis-routed. Task 3.

---

### Task 1: Model, guard, detect

**Interfaces:**
- Produces: `BrowserKind::{all, name, family}`, `Env { home }`, `guard::{read, copy_sqlite, is_forbidden, take_log}`, `detect::{detect, default_from_launch_services, DefaultBrowser, Detected}`.
- [ ] Tests: `forbidden_names_are_refused` (all six names, any case, with suffixes); `reader_never_opens_credential_files` (full synthetic Chromium + Firefox profile containing all six files; every reader runs; log has none of them); `detects_installed_and_puts_default_first`; `launch_services_plist_https_handler` (binary plist written by the test; maps bundle id to kind).
- [ ] Implement, commit `feat(importers): model, guard and detection`.

### Task 2: Chromium family

**Interfaces:** `chromium::read(env, kind) -> Result<ImportBundle>`; helpers `profile_dirs`, `read_profile`.
- [ ] Tests: `bookmarks_become_folder_tree`; `history_read_from_copy_with_wal_and_converted_to_unix` (Chrome epoch 1601); `default_search_from_preferences`; `extension_ids_exclude_disabled_and_non_store`; `session_tabs_best_effort_and_garbage_is_ignored` (SNSS); `multiple_profiles`; `opera_flat_layout`; `missing_dir_is_not_installed_error`.
- [ ] Implement, commit.

### Task 3: Arc and Dia

**Interfaces:** `arc::read(env)`, `arc::parse_sidebar(&[u8])`, `arc::parse_routing(&[u8])`, `dia::read(env)`, `dia::parse(&[u8])`.
- [ ] Tests (ported from the Swift parser): `arc_spaces_pinned_unpinned_folders`; `arc_favourites_by_profile`; `arc_tab_children_follow_tab`; `arc_split_views_keep_tabs`; `arc_atc_contains_rule_becomes_routing_rule_other_shapes_skipped`; `arc_site_rules_validate_host_and_dedupe`; `dia_favourites_and_window_tabs`; `dia_tab_without_url_skipped`.
- [ ] Implement, commit.

### Task 4: Firefox and Zen

**Interfaces:** `mozlz4::decode(&[u8]) -> Result<Vec<u8>>`, `firefox::read(env, kind)`, `firefox::parse_zen_sessions`.
- [ ] Tests: `mozlz4_round_trip`; `mozlz4_rejects_bad_magic_and_huge_size`; `places_bookmarks_tree_skips_tags`; `places_history_counts`; `zen_sessions_spaces_essentials_pinned_folders`; `zen_falls_back_to_backup_recovery`; `firefox_session_tabs_and_pinned`.
- [ ] Implement, commit.

### Task 5: Safari and Orion

**Interfaces:** `safari::read(env)`, `orion::read(env)`.
- [ ] Tests: `safari_bookmarks_plist_tree_skips_reading_list`; `safari_history_db`; `safari_permission_denied_is_needs_full_disk_access`; `orion_unknown_layout_fails_soft`.
- [ ] Implement, commit.

### Task 6: Dry run and real-machine check

**Interfaces:** `dry_run::dry_run(env, kinds) -> Vec<DryRunRow>`, `read_browser(env, kind)`.
- [ ] Tests: `dry_run_counts_per_browser_and_reports_errors`; `real_machine_counts_only` (skipped unless `ONYX_REAL_IMPORT=1`; prints counts).
- [ ] Implement, commit.

### Task 7: Converter into `TabTree`

**Interfaces:** `convert::merge_into(&mut TabTree, &ImportBundle, &ConvertOptions, Date) -> MergeReport`; `ConvertOptions { bookmarks_space: Option<Uuid> }`; `MergeReport { spaces, tabs, folders, skipped, routing_rules }`.
- [ ] Tests: `spaces_pinned_favourites_tabs_land_in_sections`; `bookmarks_become_folders_in_imported_space`; `merge_twice_is_idempotent`; `deep_folders_flatten_to_max_depth`; `merged_tree_needs_no_repair`; `non_http_urls_skipped`; `works_on_first_launch_tree`.
- [ ] Implement, commit.
