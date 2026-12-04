# AI sidebar and live folders (app side, v1) Implementation Plan

**Goal:** the 13d AI chat panel and the 13c live-folders UI in `onyx-app-mac`, on top of the existing `onyx-ai` and `onyx-live` crates.

**Architecture:**
- `features/ai/` (one `features!` line): a right-side panel laid over the page area, built on first open (no launch cost). Streaming chat through `onyx_ai::Client::chat` on a worker thread; deltas hop to the main thread. "Ask about this page" fetches the shown tab's text with the existing `PageView::page_text` (which already refuses password pages) and sends it as context. Read-only: no tool loop and no acting tools. Disabled in private windows. The panel names the provider and model it sends to.
- Settings live in the panel's settings section (the settings window is app-10's): provider, model, base URL as registered `ai.*` settings keys; the API key in the macOS Keychain (`security-framework`, already in the lock file through native-tls), never in JSON.
- Defaults: provider Anthropic, model `claude-opus-5-5`, with `claude-sonnet-5-5` offered. Model lists drop any Fable model.
- `onyx-ai` gets an Anthropic provider (Messages API over the existing transport, SSE). Rust has no official Anthropic SDK, so raw HTTP is the documented route. It sends `fallbacks: "default"` (beta `server-side-fallback-2026-07-01`), no sampling parameters, and replays assistant content blocks unchanged (thinking blocks included) so tool turns stay valid.
- `features/live/` (one `features!` line): "New live folder" submenu in the space menu and folder menu (GitHub pull requests, issues, notifications, Asana tasks, RSS or Atom feed). Tokens in the Keychain. A timer that starts a few seconds after launch asks `LiveScheduler` which folders are due, fetches on a worker thread with `UreqFetcher`, and reconciles on the main thread. Unread count = tabs in a live folder never selected (`device.last_active` has no stamp). Items are ordinary tabs, so clicking one opens it.
- New hooks (own commit): `item_menu` (sidebar row menu) and `row_badge` (trailing text on a sidebar row, also read by VoiceOver).
- `onyx-browser` gets `controller/live.rs`: create a live folder, list them, apply a reconcile without an undo step, remember dismissed pages when a live tab is closed.

**Rules:** tests make no network calls (canned transports, closure fetchers, `MemoryKeyStore`); the Keychain is never touched in tests. Sentence-case copy, a VoiceOver label on every control, no pink.

## Tasks

1. `onyx-ai`: Anthropic provider. Tests: request URL, headers (`x-api-key`, `anthropic-version`, beta), body (no temperature, `fallbacks`, tools as `input_schema`, tool results as `tool_result` blocks, raw blocks replayed), streamed text deltas, tool-use JSON fragments, refusal is an error, model list. Commit.
2. Hooks `item_menu` and `row_badge` with their call sites. Commit.
3. `onyx-browser` live helpers with tests (create once per space and source, reconcile without undo, dismiss on close). Commit.
4. `features/ai`: pure model (settings defaults, Fable filter, transcript, page context) with tests; Keychain store; panel UI; View menu item and shortcut. Commit.
5. `features/live`: pure helpers (unread count, source menu, feed URL check) with tests; menus, token prompts, scheduler timer, badges. Commit.
6. fmt, clippy `-D warnings`, tests of touched crates, self-review, report.
