# Step-1 spikes

Throwaway binaries in `spikes/`. Run each with `cargo run -p spike-<name>`. Results from macOS (Apple Silicon), 2026-12-04.

## 1. One extension controller across data stores: PASS, but don't share it

`spikes/ext-across-stores`: one `WKWebExtensionController` with a tiny MV3 extension (`ext/`), attached to two web views backed by `WKWebsiteDataStore(forIdentifier:)` stores A and B.

- The content script ran in both web views.
- Each saw its own store's cookie: A saw `store=A`, B saw `store=B`.
- **`chrome.storage.local` is shared.** After A wrote its marker, B read `store=A` back. One controller means one extension storage, whatever the data store.
- Two setup facts for step 8: the context must be granted both the host match pattern and every permission in `requestedPermissions` (without `storage`, `chrome.storage` is `undefined`), and `WKWebExtensionContext`/`WKWebExtensionController` are main-thread-only classes.

**Decision:** keep **one controller per data store** (technical-plan §4). A shared controller would leak extension state (a password manager's cache, for example) between profiles. Cookie isolation alone isn't enough. Not tested: the per-store variant with `WKWebExtensionControllerConfiguration(identifier:)`. Step 8 covers it.

## 2. DRM / FairPlay: PASS for EME, Netflix not run

`spikes/drm`: `navigator.requestMediaKeySystemAccess('com.apple.fps', …)` from a plain WKWebView (no entitlements, unsigned debug binary) on `https://example.com/` resolved with key system `com.apple.fps`.

- Netflix `https://www.netflix.com/watch/80018499`: **manual, not run.** It needs a signed-in account.
- EME access resolving doesn't prove playback. The spec §9.8 rule is not triggered, but it is not cleared either. Someone must sign in to Netflix and play a title in `cargo xtask run` once the app is bundled. If playback fails, DRM goes on the "left out" list and the user is told.

## 3. Safe Browsing interstitial: PASS

`spikes/safe-browsing`: `https://testsafebrowsing.appspot.com/s/phishing.html` with `isFraudulentWebsiteWarningEnabled = true` (what `WebKitPage` sets).

- WebKit showed its "Deceptive Website Warning" page. The title changed to "Deceptive Website Warning" and the view tree held `_WKWarningView` and `_WKWarningViewBox`.
- No `LoadFailed` event fires. The warning is an overlay on a committed navigation, so the error panel in Task 6 won't show for it.
- Evidence: `docs/spikes/safe-browsing.png` (whole-view capture via `cacheDisplayInRect:`, shows the warning). `WKWebView.takeSnapshot` (`docs/spikes/safe-browsing-takesnapshot.png`) captures the phishing page *behind* the warning, not the warning, because the warning is a native subview that it doesn't include. It is also blank if taken before the page paints. A test that must see the interstitial has to capture the view, not call `takeSnapshot`.

**Decision:** leave the setting on and add no custom UI. Tests that need to detect the interstitial should look for `_WKWarningView` or the page title, not for a load failure.

## 4. Option+digit in `sendEvent:`: PASS

`spikes/option-digit`: an `NSApplication` subclass (`define_class!`, registered before `sharedApplication`) overriding `sendEvent:`, over a page with a focused `<input>`.

- `sendEvent:` saw `keyCode 19` with `.option` before the web view acted on it. Passed through, the input became `™`. Swallowed (not calling super), the input stayed empty.
- The synthesised event was posted with `CGEventPostToPid` on our own pid. `AXIsProcessTrusted` was already true, so no permission dialog was needed. Posting to the HID tap (frontmost app) did not arrive, because the app could not become active from a terminal-launched process. Use `--manual` to press Option+2 by hand instead.

**Decision:** Option+digit shortcuts can be handled in `OnyxApplication::sendEvent:`. Match on `keyCode` plus modifiers, not on the character, because the character is already `™`.

## 5. Bitwarden from the Chrome Web Store in two stores: PASS (native messaging not tried)

`cargo run -p onyx-extensions-mac --example bitwarden_probe`, run 2026-12-05 with `ONYX_DATA_DIR` set to a temp dir. Windowless: web views load offscreen.

```
PASS installed from the Chrome Web Store (__MSG_extName__ 2026.11.0)
PASS loaded in both
PASS background started
PASS content injected (https://onyx-probe.example/login)
PASS chrome.storage per store (writes [Ok("ok"), Ok("ok")], reads [Ok("A"), Ok("B")])
FAIL host manifest found (no host manifest installed)
FAIL handshake started
ok removed both test stores
```

- Bitwarden 2026.11.0 (MV3, through the compat shim) loads in two controllers at once. Each store's `chrome.storage.local` keeps its own value.
- The two FAILs are expected on this Mac: Bitwarden.app isn't installed, so there's no `com.8bit.bitwarden` host manifest, and the extension isn't signed in, so it never calls `connectNative`. They need the user (step 8 exit check).
- The registry stored the raw `__MSG_extName__`; fixed right after by reading the default locale's messages.

**Decision:** keep one controller per store. Bitwarden needs nothing beyond the granted permissions and the shim.

## 6. Self-signed certificate override: PASS

Run as `crates/onyx-engine-webkit/tests/challenge.rs` (macOS 27, 2026-12-05): `openssl s_server -HTTP` with a throwaway self-signed certificate for `localhost`.

- With default handling, the provisional navigation fails with `NSURLErrorDomain` `-1202` (`NSURLErrorServerCertificateUntrusted`); the failing URL is in `NSURLErrorFailingURLErrorKey`. Onyx turns it into `PageEvent::CertificateError { kind: Untrusted }`.
- `webView:didReceiveAuthenticationChallenge:` receives a `WKNSURLAuthenticationChallenge` that forwards `protectionSpace`; objc2's debug message check can't find it on the class, so `challenge.rs` sends that one message raw.
- Answering `UseCredential` with `+[NSURLCredential credentialForTrust:]` of the space's own `serverTrust` lets the page load. Another port on the same host still fails (the exception is per host and port).
- HSTS: a `Strict-Transport-Security` header served over the overridden connection reaches `decidePolicyForNavigationResponse:` and the host notes it, and WebKit did not refuse a later override for `localhost`. So WebKit itself does not block the override on HSTS hosts here; Onyx's `HstsSet` / `can_bypass` rule is the gate (no proceed button). Noting a header from an overridden connection only makes Onyx stricter.

## 7. Docked picture-in-picture: NOT BUILT (could not be checked)

Step 13, Task 15 asked whether a live `WKWebView` can be moved into a small sidebar panel, cropped to its video, and back, reliably on this Mac. That needs a window on screen and someone to watch it, and this build was done without driving the screen (and without Nook's `SidebarPiPPanel.swift`, which was not in the checkout). So the question is open, not answered.

**Decision (the orchestrator's rule: if the spike fails, ship system PiP plus the card):** Onyx ships the system PiP window (toolbar button, Cmd-Option-P, optional auto-PiP) and the media-controls card. "Dock in sidebar" is hidden. `features/media/pip_panel.rs` holds the part that does not depend on the answer (panel size with a 16:9 fallback, the crop, a remembered pop-out frame, and a parent tracker that shows a web view always has exactly one parent), with tests, so docking can be added without redoing the rules.

To settle it: in a debug build, move a playing page's web view into a 240-point-wide `NSView` with `clipsToBounds`, offset by minus the video rect's origin, then back, five times, with audio playing. Look for a black frame, lost audio, or a view left without a window.
