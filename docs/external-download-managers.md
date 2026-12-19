# External Download Manager Support

Onyx can hand downloads to **Prism**, **Downie**, **`aria2c`**, or a manager you add yourself (a custom URL scheme, a command-line tool, or a Chromium-style native messaging host). Prism and `aria2c` get the same cookies, referrer and user agent the page used, so downloads behind a login work there too. If a manager doesn't take a download, Onyx keeps it.

---

## Quick Start

1. Open **Settings → General → Downloads**.
2. Under **External download managers**, Onyx automatically lists installed download managers detected on your Mac (**Prism**, Downie or `aria2c`).
3. Click **Use Prism** (or choose any manager from the **Default download manager** popup).
   - Activating Prism also approves the `prism-native-host` inside Prism.app (never one named by a manifest elsewhere), pinned to its exact contents. If Prism updates, choose it again to re-approve it for extensions; handing downloads to Prism keeps working because Onyx checks Prism.app's signature each time.
4. Click **Test** to verify Onyx can reach your manager.

### Everyday Controls
- **Quick pause / resume:** When an external manager is active, the Downloads popover header displays a **`→ <Manager>`** pill. Click it to pause or resume external handoff for the current session without changing Settings.
- **One-off flip (`Option`-click):** a download started by a link clicked with **Option (⌥)** held flips for that one download (stays in Onyx when an external manager is active, or goes to your first detected manager when Onyx is active). Option-click opens split view by default (Settings → Links), so the flip applies to links only when split view uses another key.
- **Custom managers:** Click **Add custom manager** in **Settings → General → Downloads** to add a custom URL scheme (e.g. `myapp://download?url={url_encoded}`; the scheme part must be plain text) or a CLI tool (e.g. `/opt/homebrew/bin/wget` with `-P {save_dir} {url}`). A command that exits with an error within 1.5 seconds leaves the download to Onyx. Opening an `.app` with a link isn't supported: Onyx can't tell whether the app took it.
- **Extension native messaging hosts:** Non-built-in hosts discovered on your Mac (such as `dev.prism.host`) appear in the same card with one-click **Allow / Revoke** buttons. Changes apply immediately without restarting Onyx.

---

## Architecture

The feature is split cleanly across Onyx's crate boundaries so pure Rust crates remain free of `objc2` (preserving the Windows seam):

```
WKDownloadDelegate (onyx-engine-webkit)
        │
        ▼
security::host::TabHost::download (download gate + dangerous-file warning)
        │
        ▼
Env::handoff_download ──► downloads::external::try_handoff (onyx-app-mac)
                               │
                               ├── decide_route() (onyx-downloads::external, pure Rust)
                               │     • Keeps blob:, data:, file:, about:, onyx: in Onyx
                               │     • Keeps private window downloads in Onyx unless opted in
                               │     • Checks bypass_domains & min_size_mb
                               │     • Applies the Option-click flip (captured at click time)
                               │     • Keeps POST (form) downloads in Onyx
                               │
                               ├── RouteDecision::Onyx ──► normal Onyx download
                               ├── RouteDecision::Ask  ──► native sheet (Send / Onyx / Cancel)
                               └── RouteDecision::External ──► worker thread dispatch:
                                     • NativeHost (e.g. Prism stdio JSON framing)
                                     • Scheme     (/usr/bin/open <expanded_scheme>)
                                     • Cli        (direct argv spawn, never sh -c)
                                     └─ On error + fallback_to_onyx: toast + download in Onyx
```

In parallel, **`onyx-extensions-mac`** was generalized so browser extensions (such as the Prism Download Manager Chrome extension) can talk to user-approved native messaging hosts alongside the built-in Bitwarden and 1Password hosts.

---

## File-by-File Change Map

### 1. Pure Rust Core (`crates/onyx-downloads/`)
- **[`crates/onyx-downloads/src/external.rs`](../crates/onyx-downloads/src/external.rs)** *(new)*
  - Defines `ManagerKind` (`NativeHost`, `Scheme`, `Cli`; `App` is kept only so old settings load, and is refused), `Preset`, and the built-in `PRESETS` catalog (Prism, Downie, `aria2c`).
  - Defines `CustomManager` with `validate()` and `parse_custom_managers()`.
  - Defines `ExternalConfig`, `HandoffRequest`, `RouteDecision`, `is_handoff_scheme()`, `domain_matches()`, and `decide_route()`.
  - Implements safe, shell-free template expansion (`percent_encode`, `expand_token`, `expand_args`, `expand_scheme`) and `prism_download_payload()`.
  - Unit tests cover the Prism payload, the `accepted` check, aria2c's stdin input, and routing precedence, synthetic schemes, private-window isolation, bypass domains, minimum size filtering, `Option`-click override, shell-safe template expansion, and custom manager validation.
- **[`crates/onyx-downloads/src/lib.rs`](../crates/onyx-downloads/src/lib.rs)** *(modified)*
  - Exports `pub mod external;`.

### 2. Generalized Extension Native Messaging (`crates/onyx-extensions-mac/`)
- **[`crates/onyx-extensions-mac/src/native.rs`](../crates/onyx-extensions-mac/src/native.rs)** *(modified)*
  - Keeps built-in `KNOWN_HOSTS` (`com.8bit.bitwarden`, `com.1password.1password`) with their pinned Apple Team IDs.
  - Adds `ApprovedHost`, `DiscoveredHost`, thread-safe `set_approved_hosts()` / `approved_hosts()`, `discover_hosts()`, and `binary_team_id()`.
  - Updates `Host.team_id` to `Option<String>` so explicitly user-approved ad-hoc signed hosts (like Prism's `prism-native-host`) work when their canonical binary path matches what the user approved.
  - Tightens `usable_binary()` to reject world-writable binaries (`mode & 0o002 == 0`).
  - Adds unit tests verifying unapproved rejection, approved resolution, manifest discovery, and path-mismatch rejection.
- **[`crates/onyx-extensions-mac/src/port.rs`](../crates/onyx-extensions-mac/src/port.rs)** *(modified)*
  - Adds `pub fn clear_route_cache()` so approving or revoking a native messaging host in Settings takes effect immediately without restarting Onyx.
- **[`crates/onyx-extensions-mac/examples/bitwarden_probe.rs`](../crates/onyx-extensions-mac/examples/bitwarden_probe.rs)** *(modified)*
  - Updated for `Host.team_id` changing from `&'static str` to `Option<String>`.

### 3. macOS Detection, Dispatch & Interception (`crates/onyx-app-mac/`)
- **[`crates/onyx-app-mac/src/features/downloads/external.rs`](../crates/onyx-app-mac/src/features/downloads/external.rs)** *(new)*
  - Auto-detects installed download managers via `NSWorkspace`, `/Applications`, `~/Applications`, `$PATH`, `/opt/homebrew/bin`, `/usr/local/bin`, and native messaging host manifests.
  - Reads `downloads.external.*` settings into `ExternalConfig`, syncs `downloads.external.allowed_native_hosts` into `onyx-extensions-mac`, and provides `approve_native_host()`, `revoke_native_host()`, and `activate_manager()`.
  - Implements session pause (`is_paused()` / `set_paused()`), asynchronous handoff (`try_handoff()`, `ask_handoff()`, `dispatch_async()`, `dispatch_blocking()`), Prism stdio native-host messaging, automatic fallback to Onyx on failure with user toast notifications, and `test_manager()`.
- **[`crates/onyx-app-mac/src/features/security/host.rs`](../crates/onyx-app-mac/src/features/security/host.rs)** *(modified)*
  - Adds default method `Env::handoff_download(...)` and invokes it in `TabHost::download()` after the download flood gate and dangerous-file warning, before `choose_destination`.
- **[`crates/onyx-app-mac/src/features/security/mod.rs`](../crates/onyx-app-mac/src/features/security/mod.rs)** *(modified)*
  - Implements `Env::handoff_download(...)` by forwarding to `downloads::external::try_handoff(...)`.
- **[`crates/onyx-app-mac/src/features/downloads/mod.rs`](../crates/onyx-app-mac/src/features/downloads/mod.rs)** *(modified)*
  - Exports `pub mod external;`.
  - Registers all `downloads.external.*` settings in `Downloads::register_settings()`.
  - Syncs approved native hosts on `install()` and reacts to `settings.changed:downloads.external.allowed_native_hosts` and `settings.changed:downloads.external.manager`.
  - Adds the `→ <Manager>` / `<Manager> paused` quick-toggle pill to the Downloads popover header and **External download manager…** to the popover's **More** menu.

### 4. Settings UI (`crates/onyx-app-mac/src/features/settings_ui/`)
- **[`crates/onyx-app-mac/src/features/settings_ui/downloads_ext.rs`](../crates/onyx-app-mac/src/features/settings_ui/downloads_ext.rs)** *(new)*
  - Native AppKit card rendered directly beneath the **Downloads** card on **Settings → General**.
  - Displays detected download managers with one-click **Use `<Name>`** / **Active (Use Onyx)** and **Test** buttons.
  - Provides inline rows to add, edit, test, and remove custom managers (App, URL scheme, or CLI).
  - Lists discovered non-built-in native messaging hosts with one-click **Allow / Revoke** buttons.
- **[`crates/onyx-app-mac/src/features/settings_ui/mod.rs`](../crates/onyx-app-mac/src/features/settings_ui/mod.rs)** *(modified)*
  - Declares `pub mod downloads_ext;`.
- **[`crates/onyx-app-mac/src/features/settings_ui/present.rs`](../crates/onyx-app-mac/src/features/settings_ui/present.rs)** *(modified)*
  - Adds `"MB"` unit for `downloads.external.min_size_mb`.
  - Populates `downloads.external.manager` popup dynamically with all built-in presets and valid user-defined custom managers.
- **[`crates/onyx-app-mac/src/features/settings_ui/window.rs`](../crates/onyx-app-mac/src/features/settings_ui/window.rs)** *(modified)*
  - Embeds `downloads_ext::card(&cx)` below the **Downloads** card on `Tab::General`.
  - Passes `downloads.external.custom_managers` into `choices()` for the `downloads.external.manager` popup.

---

## Settings Reference (`settings.json`)

| Key | Type | Default | Purpose |
|---|---|---|---|
| `downloads.external.manager` | `string` | `"onyx"` | Active handler: `"onyx"`, `"ask"`, a preset ID (e.g. `"prism"`, `"aria2c"`), or a custom manager ID. |
| `downloads.external.fallback_to_onyx` | `bool` | `true` | Automatically download in Onyx if external handoff fails or times out. |
| `downloads.external.min_size_mb` | `u32` | `0` | Minimum expected file size (MB) to send externally (`0` = all downloads). |
| `downloads.external.allow_private` | `bool` | `false` | Allow routing downloads from private windows to an external manager. |
| `downloads.external.bypass_domains` | `string[]` | `[]` | Domains (exact or subdomain match) that always download inside Onyx. |
| `downloads.external.custom_managers` | `object[]` | `[]` | User-defined custom managers (`id`, `name`, `kind`, `executable`, `args`, `scheme`). |
| `downloads.external.allowed_native_hosts` | `object[]` | `[]` | User-approved native messaging hosts (`name`, `binary`, `team_id`, `sha256`). |

### Supported Template Placeholders (Custom Managers)
- `{url}` — Raw download URL
- `{url_encoded}` — Percent-encoded download URL (recommended for URL schemes)
- `{filename}` — Sanitized suggested filename
- `{filename_encoded}` — Percent-encoded sanitized filename
- `{save_dir}` — User's configured Downloads folder path

---

## Security & Privacy Guarantees

- **No shell execution:** CLI tools and apps are spawned directly with an explicit executable and argument array (`Command::new` + `.args(...)`), never via `sh -c`. Spaces, quotes, and shell metacharacters in URLs or filenames cannot inject commands.
- **Scheme allowlist:** Only `http:` and `https:` GET downloads can be handed off (a form's POST can't be repeated by another app). Synthetic and local schemes (`blob:`, `data:`, `file:`, `javascript:`, `about:`, `onyx:`) always stay inside Onyx.
- **Private window isolation:** Downloads from private windows stay inside Onyx by default unless the user explicitly enables `downloads.external.allow_private`.
- **Native host hardening:** Only manifests under standard user/system `NativeMessagingHosts` folders with `type: "stdio"` and a matching `allowed_origins` entry are accepted. Binaries must reside under allowed prefixes (`/Applications`, `~/Library`, `/Library`, `/usr/local`, `/opt`), be executable, not be world-writable, and match their approved canonical path (and Apple Team ID when present).
- **Non-blocking UI:** External handoffs execute off the main thread with a timeout (20 seconds for native messaging hosts, so a manager that isn't running yet can start), preventing UI stalls.
- **Only a clear yes counts:** a native host must answer `accepted: true`; anything else keeps the download in Onyx (or cancels it when fallback is off, with a message).
- **Unsigned hosts are pinned:** an approved host without an Apple Team ID is pinned by SHA-256; a changed file is refused until approved again.
- **Gatekeeper:** files a command-line manager finishes get the same quarantine mark as Onyx's own downloads.
- **No secrets on command lines:** `aria2c` reads the link, cookies and headers on stdin, so they don't show in the process list. Custom command templates put `{url}` on the command line; don't use them for links that carry tokens.
- **The second request:** a manager fetches the file again, as Prism's own extension does. A link that works only once is used up by the time the manager asks; turn the manager off for such sites with the bypass list.

---
