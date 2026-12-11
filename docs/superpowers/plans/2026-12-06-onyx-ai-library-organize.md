# Onyx AI: answers from what you read, Organize tabs, About you

**Goal:** the assistant panel (step 13d) answers from the person's own reading with citations, organizes a space's tabs on request, and keeps a short description of the person in mind.

## What it does

- **Answer from what you've read** (Settings > Assistant, on by default). A typed question first goes to the history worker (`HistoryService::recall`), which runs `parse_query` + `search_memory` on it ("what did that article say about PFAS enzymes last week"). Up to 6 pages' best passages go with the question as numbered sources (`onyx_ai::library::question_with_sources`: 8 at most, 1,500 characters each, 12,000 together). The system prompt tells the model to cite them as `[n]`. The transcript lists the cited sources, and the **Sources** pull-down opens one in a new tab scrolled to the passage. "Ask about this page" is unchanged and sends no reading.
- **Organize tabs.** The space's tabs (titles and hosts only, at most 200, no page text) and what the person typed ("by project", "close the duplicates") go to the model with rules asking for JSON. `onyx_ai::organize::parse_plan` checks the reply: only real tab numbers, each tab once, a tab in a folder is never closed, empty or nameless folders dropped, 12 folders and 40-character names at most. The panel shows the plan; nothing changes until **Apply**, which calls `Controller::organize`: the folders and moves are one undo step, then each tab to close is closed (and archived, as any close). Tabs closed or moved since the plan was made are skipped.
- **About you** (Settings > Assistant). Free text added to the system prompt and to the Organize tabs request.

## Rules kept

- The panel stays off in private windows; recall never runs for them.
- No acting tools: the model never changes anything. Organize tabs only proposes; Apply is the person's.
- The model sees tab titles and hosts for Organize tabs, never page text or addresses' paths.
- Keys stay in the Keychain; Fable models are never offered (unchanged).

## Checks

- `cargo test -p onyx-ai` (library and organize), `-p onyx-browser` (recall, `space_tabs`, `organize`: one undo step, skips other spaces, unknown and reused tabs, never closes a moved tab), `-p onyx-history`.
- The panel's model (`features/ai/model.rs`): sources numbered and cited, About you in the system prompt, plan turns not resent as history.
- By hand on a Mac: with a key saved, ask about something read earlier and open a source; type "by topic" and press Organize tabs, read the plan, Apply, then Edit > Undo twice (closes, then folders).
