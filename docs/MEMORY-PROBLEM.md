# Onyx: the memory problem with heavy websites

A self-contained brief for any engineer or AI model. It explains the project, how Onyx is built, what has been measured, what has already been done, the hard constraints, and the open question: **can Onyx make heavy websites (Gmail, YouTube, Google Docs and the like) use much less memory, including while the user is looking at them, without making the experience worse?**

The goal is not "use less memory at any cost". **The user experience must stay the same or get better.** A solution that saves memory but makes pages slower, glitchier, reload unexpectedly, lose state, miss notifications or look worse is not acceptable.

---

## 1. The project

- **Onyx** is a free, open-source (GPL-3.0) web browser for macOS. Repo: https://github.com/AashrithKrishna/onyx.
- It combines the best features of two existing Mac browsers, **Nook** (Swift, WebKit) and **Zen** (Firefox-based). Nook's source is available locally.
- **The main promises:** much less memory than other browsers, instant launch, a polished UI, and everything working on other people's Macs, not just the owner's.
- **Releases so far:** 1.0, 1.0.1, 1.1.0, 1.1.1, 1.2.0 (all on 6 Dec 2026). 1.2.1 is being finished (see §5). Auto-updates through Sparkle work.
- **Users:** the owner and friends, on Apple Silicon Macs (arm64 only). Minimum macOS is 15.5; the owner runs macOS 27.

## 2. How Onyx is built

- **Language and UI:** Rust everywhere. The UI is native AppKit through the `objc2` crates (objc2 0.6.5; objc2-foundation, objc2-app-kit and objc2-web-kit 0.3.2). There's no Electron and no web UI for the chrome.
- **Page engine:** Apple's **WebKit**, through `WKWebView`, the same engine Safari uses. Not Chromium, not Gecko. **This is fixed and won't change.**
- **WebKit's process model:**
  - the app process (`onyx`, the UI);
  - one `com.apple.WebKit.WebContent` process per web page, roughly;
  - one shared `Networking` process and one `GPU` process.
  - Page memory lives almost entirely in the WebContent processes, which WebKit owns.
- **Crates:**
  - `onyx-core`, `onyx-browser`, `onyx-settings`, `onyx-store` and others are pure Rust;
  - `onyx-engine-webkit` wraps WKWebView;
  - `onyx-app-mac` is the AppKit app;
  - `xtask` is the build, test and release tooling.
- **Private WebKit API is allowed** but only in `crates/onyx-engine-webkit/src/private.rs`, and each selector must be guarded with `respondsToSelector:` so Onyx still works if Apple removes it. Onyx isn't on the Mac App Store, so private API use is acceptable.
- **Signing:** a self-signed code-signing identity, with no paid Apple Developer account, so no restricted entitlements. The hardened runtime is on, with `com.apple.security.cs.disable-library-validation`.
- **Tabs:** a tab is a model row until shown. A web view is created on demand. A "sleeping" tab has no web view: it keeps a JPEG snapshot, its URL and WebKit's `interactionState` (back/forward list, scroll and so on), and wakes by building a new web view and restoring that state.

## 3. Measurements (real numbers, 6 Dec 2026)

Measured as `phys_footprint` of the app plus every process macOS says it's responsible for (`responsibility_get_pid_responsible_for_pid`). That's the same as Activity Monitor's grouped figure, or slightly more.

**The owner's real browser (Onyx 1.1.1, ~13 tabs, all awake):**

| | Memory |
|---|---|
| Total | **5.1 GB** across 28 processes, 18 of them WebContent |
| Largest WebContent processes | 863, 658, 603, 594, 589 MB, then nine of 100–280 MB |
| The app process (UI) | 179–199 MB |
| GPU, Networking | ~58 MB, ~41 MB |

**The same browser after putting every tab but one to sleep:** total **1.27 GB**. The one awake tab (**Gmail**) was **958 MB**, the app process 179 MB, everything else ~100 MB.

**Nook at the same moment (3 web pages, different sites):** 0.48 GB total; the app process is 183 MB.

**Synthetic test (`ONYX_SELFTEST_ONLY=mem`, 15 awake tabs of local test pages):**

| | Memory |
|---|---|
| Baseline, no tabs | ~120 MB (app only) |
| 15 awake tabs | **0.71–0.82 GB** (15 WebContent processes, ~610–710 MB together; app ~105 MB) |
| 5 s after sleeping all hidden tabs | 130 MB (1 page left awake, 0 cached processes) |
| After closing all tabs | 110 MB |

**Earlier release-build benchmark** (25 real sites, all awake): Onyx 3.64 GB vs Nook ~8 GB.

**What the numbers say:**
- The UI process is ~105–200 MB and is mostly Apple's own frameworks (AppKit, WebKit client side, Core Animation), not Onyx's Rust code.
- Sleeping works: a sleeping tab costs about 0 MB beyond its snapshot, and WebContent processes exit.
- The real cost is **awake pages**, above all heavy web apps. **One active Gmail is ~800–960 MB.** Chrome and Safari use about the same for Gmail.

## 4. Where the memory in a heavy site goes (Gmail as the example)

Inside one WebContent process:
- **The JavaScript heap.** Gmail ships several MB of JS: compiled code, JIT code, and object graphs for mail, threads, contacts and the Chat, Meet and Calendar widgets.
- **The DOM and layout trees.** Thousands of nodes for the inbox and the side panels.
- **Decoded images.** Avatars, inline images and the sprite sheets.
- **Graphics.** Compositing layers and backing stores (tiles), the rendered surfaces for what's on screen.
- **WebKit caches.** The memory cache of resources, the font cache and the page cache (back/forward).
- **Live connections and workers.** Push channels, service workers and shared workers.

The JS heap and the DOM belong to the site. A browser can't shrink them directly without changing what the site does.

## 5. What Onyx already does (1.2.1, being shipped)

1. **Sleeping:**
   - the default "Standard" mode keeps at most **5 hidden tabs awake**; the rest sleep after **10 minutes hidden** (previously 30 minutes with no cap, the cause of the 5.1 GB);
   - a "Power saving" mode keeps 3 awake and sleeps after 5 minutes;
   - **never slept:** tabs playing audio or video, capturing the camera or mic, or with unsent form input.
2. **Hidden-page timer throttling** (WebKit's private page-visibility throttling, on for every page).
3. **Clearing WebKit's web process cache,** so released pages' processes exit instead of being cached.
4. **Memory pressure:** on macOS memory warnings, the oldest hidden tabs sleep immediately.
5. **Smaller sleep snapshots** (480 px wide, JPEG quality 0.5) and **one spare pre-made web view** instead of two.
6. **Content blocking** (a built-in ad and tracker blocker through `WKContentRuleList`), which removes ad scripts and trackers.
7. **PDFs** open in a native PDFKit view, not in a web page process.

**Private WebKit levers confirmed present on macOS 27 (not all used yet):**
- turning the process cache off, and clearing it, plus reading its size;
- turning off the back/forward (page) cache;
- turning off the prewarmed process;
- aggressive suspension under memory pressure;
- hidden-page DOM timer throttling and process suppression.

**Not found:** a public or private per-page "simulate memory pressure / drop caches now" call, and process sharing between pages beyond a private related-web-view configuration (not yet tried).

## 6. The goal

- **The owner's target:** **1 GB total for 15 awake tabs** of typical real browsing, which would include heavy sites such as Gmail, YouTube and Google Docs. This is deliberately ambitious.
- The synthetic 15-tab test already meets it at ~0.7–0.8 GB, but real heavy sites don't. **A single active Gmail uses ~0.9 GB on its own.**
- The owner's question: **is it truly impossible to cut the memory of an active or visible heavy site like Gmail, and of hidden-but-awake heavy tabs, well below what other browsers use?**

## 7. Hard constraints (a solution must meet all of them)

1. **WebKit only,** through WKWebView. No Chromium, no Gecko, no custom engine.
2. **No user-experience regression; ideally an upgrade.** Specifically:
   - switching to any tab feels instant (no visible reload or blank flash for recently used tabs);
   - audio and video keep playing in the background, and calls (Meet, Zoom web) never drop;
   - notifications keep arriving (new Gmail mail, Slack and so on), at least for tabs the user cares about (pinned or favourites);
   - form input, scroll position, logins and in-page state are never lost;
   - pages render at full quality: no lower-resolution images, no disabled features the user would notice;
   - animations and scrolling stay smooth (the swipe frame test fails on any frame over 25 ms).
3. **Works on other people's Macs:** macOS 15.5 and later, any Apple Silicon Mac, no setup required.
4. **Private APIs** allowed only if guarded and if Onyx degrades gracefully without them. No restricted entitlements, because there's no paid Apple Developer account.
5. **Safety:** no disabling of security features (for example, the fraudulent-website warning stays on), no injected scripts that could break sites or leak data, and private windows never write to disk.
6. **Measurable:** every change must be measured before and after with the method in §3 and kept only if it helps. The release gate fails a release whose bench memory is 20% above the saved baseline.

## 8. What we want from you

1. **Is there a viable way** to substantially reduce the memory of:
   - (a) a **visible, in-use** heavy web app like Gmail, YouTube or Google Docs;
   - (b) **hidden but awake** heavy tabs (kept awake for instant switching, notifications or media)?

   For each idea, say which part of the memory (§4) it targets, how much it might save (with reasoning), and its risk to the user experience.
2. **Concrete WebKit mechanisms,** public or private, through WKWebView, WKPreferences, WKWebViewConfiguration, WKProcessPool, WKWebsiteDataStore and `_WK*` SPI, that could:
   - shrink caches;
   - release decoded image and backing-store memory for hidden pages;
   - suspend hidden pages without breaking notifications;
   - share processes across same-site tabs;
   - or otherwise lower per-page cost.

   Name the selectors where you can, and whether they exist on recent macOS.
3. **Browser-level strategies** that keep or improve the experience. For example:
   - smarter predictive sleeping (keep awake what you'll switch to next);
   - "freezing" instead of sleeping for notification tabs;
   - service-worker or Web Push based notifications for sleeping tabs;
   - restoring state so well that sleeping is invisible.
4. **What other browsers do:**
   - Safari's tab handling and memory policies;
   - Chrome's Memory Saver and tab freezing;
   - Edge's sleeping tabs;
   - Arc and Firefox.

   What could Onyx adopt with WebKit?
5. **What is genuinely impossible,** stated plainly with the reason, so the owner can set realistic expectations.

Answer with specifics and trade-offs, not general advice. Where a number is an estimate, say so.
