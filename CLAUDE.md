# Onyx: notes for agents

Onyx is a free, open-source (GPL-3.0) Mac browser that combines the best of Nook and Zen, rewritten in Rust. Pages are drawn by Apple's WebKit (WKWebView). Everything around the page (sidebar, spaces, tabs, settings, command bar, Library and the rest) is native AppKit written in Rust through objc2. The goals are a polished UI, much less memory than Nook (sleeping tabs, lazy loading) and an instant launch. Windows is planned for after the Mac version is final, so the core crates stay free of objc2.

Repo: https://github.com/AashrithKrishna/onyx. Releases: GitHub Releases. Update feed: `appcast.xml` on the `gh-pages` branch, served at https://aashrithkrishna.github.io/onyx/appcast.xml.

## Working together (two people, several agents)

- **Other people use Onyx on their own Macs.** Never assume the owner's setup. Fonts, the Safari version, the macOS version (minimum 15.5), the size and spacing of the window buttons, display scale, text size, language, light or dark mode, Increase Contrast and Reduce Transparency all vary. Behaviour that depends on the machine must adapt at runtime. Test the way a fresh Mac would: bundled resources only, a fresh data folder.
- **No known flaws.** Any limitation you would write in a report is an open bug: fix it before calling the work done. A setting that is shown but does nothing is a bug: build it or remove it.
- **Branches.** Each person and each agent works on their own branch in their own git worktree (`git worktree add ../onyx-wt/<branch> <branch>`). Never run `git checkout` or `git switch` in someone else's checkout. Merge through pull requests or the person orchestrating. Two writers never touch the same files at once.
- **Commits.** No `Co-Authored-By` or "Generated with" lines (the owner's rule). One commit per feature or fix, with a message that says what changed for the user. Nothing secret, nothing from anyone's real browsing data.
- **Pushing and releases.** Push only tested work. Publish a release only after the gate passes (see Releasing).

## Layout

- `crates/onyx-core`, `onyx-engine`, `onyx-settings`, `onyx-browser`, `onyx-store` and the other `onyx-*` crates without `-mac` or `-webkit` are pure Rust with no objc2. They must pass `cargo check --target x86_64-pc-windows-msvc` (the Windows seam).
- `crates/onyx-engine-webkit` wraps WKWebView: data stores, page scripts, delegates, private selectors (`src/private.rs`) and the user agent (`view.rs`, `safari_ua_suffix()`).
- `crates/onyx-app-mac` is the AppKit binary. App code lives in `src/features/<name>/`, one folder per feature, plus `src/context.rs` (`AppContext`, what every feature gets, including typography). Features plug in through the `Feature` trait and the `features!` registry in `features/mod.rs`. A new feature adds one line to `features!`. A missing hook goes in its own commit as a no-op default method plus its one call site.
- `xtask` holds the build tools: `cargo xtask run | bundle | selftest | frames | bench | gate | release | sparkle | keys | sign | signing-identity | verify-dr | secrets | notices`.
- `scripts/`: `make-signing-identity.sh` and `make-update-key.sh` (one-time owner setup, run by a person, never by an agent).
- Plans and specs: `docs/superpowers/plans/`, `docs/release.md`, `docs/INSTALL.md`, `docs/spikes.md`.

## What to use for what

| You want to… | Use | Notes |
|---|---|---|
| Run Onyx while developing | `cargo xtask run` | Builds the bundle and opens it. Set `ONYX_DATA_DIR=/tmp/onyx-dev` so your real data is untouched. |
| Build the .app without opening it | `cargo xtask bundle` (add `--release` for a release build) | Output goes to `dist/Onyx.app`. |
| Check that a change works | `cargo test -p <crate>` for logic; `ONYX_SELFTEST_ONLY="<section>" cargo xtask selftest --out <dir>` for UI | Every feature has self-test steps in `features/self_test/`. Add a step for anything new. |
| Check everything before merging | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, then the full `cargo xtask selftest` | The full self-test takes ~15–20 min and runs hidden. |
| Check swiping still feels instant | `cargo xtask frames --release --allow-60hz` | Only on a quiet Mac. It fails if other heavy work is running. |
| Check memory and launch speed | `ONYX_DATA_DIR=<tmp> cargo xtask bench` | Hidden. Opens 30 tabs from `bench/urls-30.txt`. |
| Add a feature | A new folder in `crates/onyx-app-mac/src/features/`, one line in `features!`, logic in a pure crate if it can be | Look at a similar feature first and copy its shape. |
| Add a setting | Register it in the feature's `register_settings` (or `onyx-settings` / `onyx-browser/src/prefs.rs`), add a catalogue row in `onyx-settings/src/catalogue.rs`, and make something read it | The settings audit test fails on keys nothing reads. |
| Add or change tab, space or folder behaviour | `onyx-core` (tree, order keys, undo) and `onyx-browser` (controller and intents) | Pure Rust with unit tests; the UI only calls intents. |
| Talk to WebKit | `onyx-engine-webkit` (`view.rs`, `delegate.rs`, `script.rs`, `caps/`) | Private selectors only in `private.rs`, each guarded. Page scripts run in an isolated content world when they must not be tampered with. |
| Show a bundled HTML page (welcome tour, reader, what's new) | `onyx_engine_webkit::local_page::LocalPage` with a folder in `crates/onyx-app-mac/resources/` | Served on the `onyx://<host>/` scheme with a strict CSP. |
| Fonts and text sizes | The typography roles in `context.rs` and the type scale in `onyx-core::fonts` | Never a hard-coded font or size in a view. |
| Colours and themes | `onyx-core::theme` (presets, `.onyxtheme` files) and `features/themes/` | Space themes apply through the theme feature. Don't set colours ad hoc. |
| Store data | `onyx-store` (atomic JSON writes, backups, SQLite with FTS5 for history) | Never `std::fs::write` user data directly. Use the atomic writer. |
| Show a short message to the user | `Banners::toast` (`features/toasts/`) or `window::sheet::notice` | Pop-ups are sheets on their window, never free-floating. |
| Find features in Nook or Zen to copy | Nook's source: `github.com/nook-browser/nook`. Zen's: `github.com/zen-browser/desktop` (branch `dev`). | Behaviour can be copied; names, logos and art cannot (Nook's trademark rules). |
| Make a release | `cargo xtask release`, then `cargo xtask gate --allow-60hz`, then `cargo xtask release --publish` | See Releasing below. Only the owner's Mac has the signing identity and update key. |
| Report or track a bug | A GitHub Issue with a screenshot, macOS version and steps | Bugs that only show on someone else's Mac count. |

## Rules for the code

- Pins: objc2 `=0.6.5`; objc2-foundation, objc2-app-kit and objc2-web-kit `=0.3.2`. Hold a `MainThreadMarker` for every AppKit call.
- Private WebKit selectors go only in `crates/onyx-engine-webkit/src/private.rs`. Guard each with `respondsToSelector:`, and give every `unsafe` a `// SAFETY:` comment.
- Bundle ID `io.github.aashrithkrishna.onyx`. Data lives in `~/Library/Application Support/Onyx`. Never write anything under `com.gstudios.nook`. Imports read Nook's and Zen's data read-only. Passwords are imported only when the user asks, from Chromium-based and Firefox-based browsers or a CSV; Safari's can't be read (Apple's Passwords app export only).
- Never disable `isFraudulentWebsiteWarningEnabled`. UI copy is in sentence case, and every control has a VoiceOver label. No pink in the UI.
- Fonts and sizes: every native label takes its font from the typography roles and the one type scale in `context.rs` and `onyx-core::fonts`. Never hard-code `systemFontOfSize`, `fontWithName` or a literal size in a view. A fresh install uses the system font everywhere.
- Window chrome: lay out anything near the window buttons from the real `standardWindowButton` frames, never from fixed offsets.
- Page scripts never take the person's input away. A script may call `preventDefault` or stop an event only while a setting that is off by default is on, and it must check `e.composedPath()[0]` and `document.activeElement`, never `e.target` alone: a text box inside a shadow tree shows up as its host. The self-test section "typing" sends every kind of input to every kind of element and fails if anything is cancelled; it must pass before a release.
- Private windows never write to disk: no history, no site choices in `settings.json`, no downloads list.
- Before a task is done: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, the relevant self-test sections, and a review of your own diff. No CodeRabbit (the owner's decision).

## Running and testing (never touch real user data, never show windows)

- **Never override `HOME`.** macOS then shows a "Keychain Not Found" dialog. To keep real data untouched, point Onyx at a scratch folder with `ONYX_DATA_DIR=/some/tmp/dir`.
- **Test windows never appear on screen, never take focus and make no sound.** The self-test runs hidden: Prohibited activation policy, windows parked off screen and transparent, never made key, muted, with a window-server guard. A final "focus" check fails the run if the hidden instance ever became active or got a key window, because that once stole the owner's keystrokes. Never synthesise system-wide input or screenshot anything but Onyx's own test windows.
- `cargo xtask selftest --out <dir>` is the full in-app self-test (~540 checks, ~15–20 min). `ONYX_SELFTEST_ONLY="section,section"` runs selected sections. Steps live in `features/self_test/` (`steps.rs`, `stream_a.rs`, `stream_b.rs`, `stream_c.rs`, `d_tools.rs`, `hover.rs`, `swipe.rs`); a step can `retry(n)` when it waits on real async work.
- `cargo xtask frames --release --allow-60hz` is the swipe frame test (part a: no frame over 25 ms while tracking, neighbours ready; part b: hitches via xctrace, needs full Xcode). **It needs a quiet Mac.** Other builds or self-tests running at the same time make it fail.
- `cargo xtask bench` is the memory and first-frame bench. It runs hidden and needs `ONYX_DATA_DIR`.
- Builds on a shared Mac: `RUSTC_WRAPPER=sccache CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2` (or 3). Free disk space is tight on the owner's Mac. Don't create extra `target` folders, and clean up temp output (frames traces, test data stores).

## Releasing (see `docs/release.md`)

1. Bump `[workspace.package].version` in `Cargo.toml`, commit, and tag `v<version>` at HEAD.
2. `cargo xtask release` (dry run: builds, signs with the "Onyx Signing" identity, packs the dmg and zip, signs the update with the Sparkle EdDSA key, writes the appcast).
3. When the release touches swiping, the sidebar, page loading, rendering or memory (or after a big multi-branch merge): `cargo xtask gate --allow-60hz` on a quiet Mac (~7 min: the swipe frame test plus one bench run against the saved baseline, failing on 20% worse). Other releases skip it with `--no-gate "<reason>"` on the publish command (the owner's rule). It records the frame test and bench per commit in `dist/gates/<commit>.json`, and `--publish` refuses without a passing record for HEAD. Never edit a gate record by hand.
4. Push main and the tag, then `cargo xtask release --publish` (creates the GitHub release and pushes `gh-pages`). The working tree must be clean.
5. Fill in the release notes summary (`gh release edit`).

The signing identity and the update key live only in the owner's login Keychain, with offline backups. Never put a private key, password or token in the repo, a commit, an issue or a release asset. `cargo xtask secrets` scans for them.

## History (what has been built, 4–6 Dec 2026)

- **4–5 Dec: 1.0 built from the plan** (steps 0–13): the workspace; WebKit pages; the sidebar and tab tree; sleeping tabs and fast start; spaces with separate logins, essentials (favourites), pinned tabs and nested folders; the command bar with history search by page text; site routing rules; the built-in ad blocker; split view (up to 4) and Glance; compact mode; themes (gradients, grain, Zen's preset pages, a colour wheel, and a theme editor with Simple, Advanced and Developer modes, schedules and `.onyxtheme` files); Chrome Web Store extensions; the Little window; links from other apps; synced windows; importing from Nook and Zen; Boosts and Zap; live folders (GitHub, Asana, RSS); site tweaks; downloads; find; zoom; PiP; Settings at Vivaldi's level of options; the welcome tour; the Sparkle updater. Swiping between spaces follows Zen and Firefox's swipe rules and switches the moment you lift your fingers, with spare pages so it never stalls.
- **6 Dec: 1.0 shipped** (GitHub release v1.0), followed by a fix build: the downloads list with a progress ring, swipe right to close the Library, swipe anywhere on the sidebar, New tab at the top with Nook's Clear, hover-card fixes, and the teal onyx stone icon (with Dark and other stone finishes).
- **6 Dec: 1.0.1** (first signed release, auto-updates on): Onyx identifies as this Mac's Safari version, which fixes Google Docs' "browser not supported" banner and Google AI search. It also brought media cards, loading and sound icons on rows, the link status bar, custom icons, bookmarks, many rebindable shortcuts, all 48 commands in the bar, and window and tab settings.
- **6 Dec: 1.1 in progress**, built in five streams from the gap analysis (only the necessary rows):
  - A, window and media: content gap, vibrancy, haptics, grey inactive windows, expand on hover, media cards.
  - B, tabs and spaces: multi-select with bulk actions, tab tear-off to a new window, folder tools, routing, Ctrl+scroll space switch.
  - C, command bar and Library: one search across the Library, bookmarks, global shortcuts, onyx:// links, open at login, the site info padlock.
  - D, page tools and privacy: swipe back and forward in the page, pinch zoom, reader view, save page as, view source, region screenshots, pop-up blocking, ad blocker list controls.
  - E, extensions and onboarding: the extensions manager, a search-engine step in the welcome tour, live folder options, backup settings.

  An independent review's findings were all fixed. Still open before the 1.1 release: one consistent type system (a fresh install on a friend's Mac showed serif fonts and mixed sizes), toolbar layout from the real window-button frames (the buttons overlapped back and forward on that Mac), and an audit for other assumptions about the owner's Mac.
- **6 Dec: find anything you've read** (branch `feature/find-anything-read`, plan `docs/superpowers/plans/2026-12-06-onyx-read-memory.md`): the page script reports passages that stayed on screen long enough to read; `onyx-history::memory` keeps them per page (no schema version bump) and searches them by words, phrases, site and time ("pfas enzyme on github last month"); a "Words on page" result opens scrolled to the passage (text fragment). Privacy > Remember what you read turns it off. Self-test section `memory`; the tracker's tests run with `node crates/onyx-engine-webkit/tests/read_tracker.mjs`.
- **6 Dec: Onyx AI** (same branch, plan `docs/superpowers/plans/2026-12-06-onyx-ai-library-organize.md`): the assistant answers from what you read with numbered sources (`onyx_ai::library`, `HistoryService::recall`) and a Sources menu that opens each at the passage; Organize tabs proposes folders as checked JSON (`onyx_ai::organize`) and applies them only on Apply (`Controller::organize`, one undo step); Settings > Assistant > About you and Answer from what you've read.
- **Later:** the themes store (1.2), sync between Macs, Windows, the AI sidebar and tab organizer, and the `cargo-about` licence notices.
