# Onyx: notes for agents

- Crates: `onyx-core`, `onyx-engine`, `onyx-settings` are pure Rust (no objc2) and must `cargo check --target x86_64-pc-windows-msvc`. `onyx-engine-webkit` wraps WKWebView; `onyx-app-mac` is the AppKit binary; `xtask` bundles (`cargo xtask run`) and benchmarks.
- App code layout: `crates/onyx-app-mac/src/features/<name>/`, one folder per feature, plus `src/context.rs` (`AppContext`, what every feature gets). Features plug in through the `Feature` trait in `features/mod.rs`. To build a feature, touch only its own folder (steps 4–13 already have stub folders registered in `features!`); a brand-new feature adds exactly one line to `features!`. A missing hook goes in its own commit as a no-op default method plus its one call site.
- Plans live in `docs/superpowers/plans/`. Work one task at a time; TDD; commit per task.
- Pins: objc2 `=0.6.5`; objc2-foundation / objc2-app-kit / objc2-web-kit `=0.3.2`. Hold a `MainThreadMarker` for every objc2 call.
- Private selectors only in `crates/onyx-engine-webkit/src/private.rs`, each guarded by `respondsToSelector:`, every `unsafe` with a `// SAFETY:` comment.
- Bundle ID `io.github.aashrithkrishna.onyx`; data in `~/Library/Application Support/Onyx`. Never write to anything under `com.gstudios.nook`.
- Never disable `isFraudulentWebsiteWarningEnabled`. UI copy in sentence case; every control has a VoiceOver label.
- Before marking a task done: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, tests, and `cr review`.
- Never override `HOME` when running Onyx or tests: macOS then shows the user a "Keychain Not Found" dialog. To keep the user's data untouched, point Onyx at another data directory (`ONYX_DATA_DIR`, added in step 3) instead. Never send input to, or screenshot, anything but Onyx's own windows.
- When waiting for your own `cr review`, wait on its PID or its output file, never on `pgrep -f "cr review"` (that matches every builder's prompt text and never ends).
