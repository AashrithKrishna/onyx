# Look it up, Translate page, Developer panel (step 17, in 1.0)

Three small features. Each is its own folder under `crates/onyx-app-mac/src/features/` with one
`features!` line. Pure logic (prompts, rendering, parsing) is free of AppKit and tested first.

## Hooks (own commits)

1. `onyx-engine-webkit`: new `extra_menu.rs` (page context-menu items a host adds: "Look it up"
   after WebKit's "Search Web" item when text is selected, "Translate page" always) and
   `inspector.rs` (`set_inspectable`, `show`). The one private selector (`_inspector`, then
   `show`) lives in `private.rs`, guarded by `respondsToSelector:`. `menu.rs` gets two call lines.
2. `onyx-browser`: the bar turns "Look it up: <query>" into `BarOutcome::LookUp(query)`; the
   app's `finish` sends it to the features as the action `lookup.query:<query>`. Two new
   commands, `translate-page` and `show-developer-tools`, show in the bar and run as
   feature actions.

## 1. Look it up (`features/lookup`)

- Query from the bar or from the selection menu opens a tab at `onyx://lookup/<id>`; the feature's
  `page_content` shows a `LocalPage` (host `lookup`) in it. Files (index.html, css, js) are
  written once to a temp folder that is removed on quit.
- One streaming call through `onyx-ai` with no tools and the AI feature's provider, model and
  key. Defaults are Opus 5.5 / Sonnet 5.5; a Fable model id is replaced by the default.
- The model writes Markdown with a final "Sources" list of links. A small renderer escapes all
  text, allows only `http`/`https` links, and the page script posts clicks to the app, which
  opens them in a new tab (the page itself can never navigate).
- No key: a friendly page that says to add one in Settings. Nothing is sent.

## 2. Translate page (`features/translate`)

- Apple's Translation framework on macOS 15 works only through a SwiftUI `.translationTask`
  host, and its direct session needs macOS 26. Neither is reachable from Rust and objc2 alone
  (the Swift bridge is not built yet), so the fallback is the AI client, with a visible
  "Translated by AI" note on the page.
- Only when the user chooses Translate (menu, bar or context menu). The script runs in an
  isolated content world, gathers visible text nodes (capped), the app sends them as a JSON
  array, and writes the translated strings back in place.
- Private windows: Apple on-device only, never the AI. Since Apple's is not reachable, a private
  window shows a message and sends nothing.

## 3. Developer panel (`features/devtools`)

- "Show developer tools" (Cmd-Opt-I) in the View menu and the bar opens the Web Inspector for the
  shown page. `developer.web_inspector` (already in the catalogue) now defaults to off and is
  applied: pages get `isInspectable` only when it is on. With it off the command says so.
