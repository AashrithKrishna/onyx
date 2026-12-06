# Find anything you've read: implementation plan

**Goal:** Typing what you remember about something you read ("that pfas enzyme article on github last month") in the command bar finds the passage you read, and choosing it opens the page scrolled to that passage. Onyx records what was on screen long enough to read, not only a snapshot of the page two seconds after it loaded.

**Why:** step 6 already indexes page text, but one snapshot per URL taken 2 s after `LoadFinished` misses everything a page loads later (infinite scroll, single-page apps, comments), matches words only, ignores when and where you read it, and opens the page at the top.

## Architecture

- **Page script** (`onyx-engine-webkit/src/script.rs`, the existing main-frame script): a reading tracker. An `IntersectionObserver` watches text blocks (`p, li, h1–h6, blockquote, pre, dd, dt, figcaption, td, th` and leaf `div`s with 80+ characters of their own text, picked up again by a throttled `MutationObserver` so scroll-loaded content counts). Once a second, while the page is visible, the window focused and the user active in the last 60 s, each block at least half on screen gains a second of dwell. A block counts as read when it was on screen at least `max(1.5 s, words × 100 ms)` (capped at 20 s). Read blocks go to the app as `{t:"read", v:[{text, h, ms}]}`, at most 40 per message, at most every 10 s and on `pagehide`/hidden. Nothing is sent on a page with a password field; text inside `nav, header, footer, aside, form, [aria-hidden=true]`, inputs and editable areas is skipped. Text is whitespace-collapsed, 40–2000 characters.
- **`onyx-engine`**: `PageEvent::ReadPassages(Vec<ReadPassage>)`, `ReadPassage { text, heading, ms }`. `onyx-engine-webkit`'s `script_event` parses `read` and bounds everything (the page is untrusted): at most 40 items, control characters removed, text ≤ 2000 chars, heading ≤ 200, `ms` ≤ 1 h.
- **`onyx-history::memory`** (pure):
  - Tables `passages` and `passage_fts` (FTS5 over title, heading, body, site; same tokenizer as `page_fts`), created with `IF NOT EXISTS` on every open. **No `user_version` bump:** the tables are additive, so a 1.0.x build can still open a database a newer build wrote (it would refuse a v2). Passages without a history row are never returned (every query joins `history`) and are removed by `drop_orphans`, which `delete_url`, `prune` and `clear_range` already run.
  - `record_passages(url, title, &[Passage], at, private)`: needs a history row, http(s) only, `private` writes nothing. One row per (profile, URL, text hash); a repeat read keeps the larger dwell and moves `last_read` forward. At most 100 KB of passage text per page.
  - `parse_query(text, now, utc_offset) -> MemoryQuery`: words, quoted phrases, `site:x` / `on x.y` / `from x.y`, and time words (today, yesterday, recently, this/last week, this/last month, this/last year, N days/weeks/months ago, in <month>). Conversational filler ("that", "article", "i read", …) is dropped unless nothing else is left.
  - `search_memory(&MemoryQuery, limit) -> Vec<MemoryHit>`: FTS over passages with every word required (quoted prefix terms, as in `search_page_text`, so no operator reaches the parser), then all words optional if that found nothing. Score = bm25 (title 3, heading 2, body 1, site 2) + `0.3 × ln(1 + dwell seconds)` + a 30-day recency term. One hit per page, its best passage. Pages with page text but no passages still come back from `pages`, ranked after passage hits of equal text score. Site and time filters apply to both.
  - `jump_url(url, passage)`: the page URL plus a text fragment (`#:~:text=start,end`, first and last six words, `-`, `,`, `&` and non-unreserved characters percent-encoded), keeping any existing fragment. WebKit scrolls to and highlights it.
- **`onyx-browser`**: `PageRecorder::on_read_passages` (worker job, private writes nothing, setting off writes nothing); `HistoryService::search_text` runs `search_memory` and returns `PageMatch` with the jump URL. `BarSession` opens a "Words on page" result at its jump URL.
- **Setting:** `bar.remember_reading` (default on), "Remember what you read", Privacy.
- **App:** the command bar feature forwards `ReadPassages` for the tab's page to the recorder with the tab's private flag; settings UI row; self-test step.

## Rules kept

- Private windows record nothing (recorder returns before queueing; DB returns before touching the connection).
- Deleting history (one URL, a range, all, pruning) deletes its passages.
- No network, no new dependencies.
- The synchronous keystroke path is unchanged; memory search runs on the history worker like page-text search did.

## Not in this step (next)

- Meaning search (on-device sentence embeddings through Apple's NaturalLanguage framework), behind a pure `Embedder` trait, fused with the keyword ranking.
- A "Read" section in the Library with longer results and filters.
- Keeping what you read longer than history's 100 days.

## Checks

- `cargo test -p onyx-history -p onyx-browser -p onyx-engine -p onyx-settings` (memory parsing, storage, ranking, jump URLs, privacy, deletion, recorder jobs).
- The tracker's pure functions run under Node in `crates/onyx-engine-webkit/tests/read_tracker.mjs`.
- On a Mac: `cargo test -p onyx-engine-webkit`, `cargo clippy --workspace --all-targets -- -D warnings`, `ONYX_SELFTEST_ONLY="memory" cargo xtask selftest --out <dir>`, then by hand: read a long article for a minute, open the bar, type three words from the middle, choose the result, see the page scroll to the highlighted passage.
