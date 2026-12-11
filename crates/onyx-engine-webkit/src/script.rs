//! The page script: reports first paint, whether a form has unsent input, the page's icon
//! links and what the user read, through the `onyx` message handler. Main frame only. Typed
//! input marks the page dirty until it navigates away: a submit may be cancelled or cover
//! another form, so it doesn't count as sent.
//!
//! Reading: text blocks at least half on screen (or filling a third of it) gain a second of dwell
//! for every second the page is visible, the window focused and the user active in the last
//! minute. A block that reached `max(1.5 s, 100 ms a word)` (at most 20 s) is reported once, and
//! again when its dwell grew by 5 s, in batches of 40 at most every 10 s, on hide, and when the
//! address changes without a load. Nothing is reported from a page with a password field, and
//! nothing inside navigation, headers, footers, asides, forms or editable areas.
//! `tests/read_tracker.mjs` runs it against a fake page in Node.

pub(crate) const HANDLER: &str = "onyx";

pub(crate) const SOURCE: &str = r#"(() => {
  const post = (m) => { try { window.webkit.messageHandlers.onyx.postMessage(JSON.stringify(m)); } catch (_) {} };
  let painted = false;
  const paint = () => { if (!painted) { painted = true; post({ t: "paint" }); } };
  try {
    new PerformanceObserver((list) => { if (list.getEntries().length) paint(); })
      .observe({ type: "paint", buffered: true });
  } catch (_) {}
  // Scrolling, wheel, keys and clicks counted, so the app can tell whether a hidden tab's last
  // picture is still current (read with `__onyxTouches`).
  let touches = 0;
  for (const ev of ["scroll", "wheel", "keydown", "pointerdown", "input", "play", "playing"]) addEventListener(ev, () => { touches++; }, { capture: true, passive: true });
  try { Object.defineProperty(window, "__onyxTouches", { get: () => touches, enumerable: false }); } catch (_) {}
  let dirty = false;
  const setDirty = (v) => { if (v !== dirty) { dirty = v; post({ t: "dirty", v }); } };
  post({ t: "dirty", v: false });
  const typed = (el) => el && (el.isContentEditable ||
    (/^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName) && !/^(search|button|submit|reset|hidden)$/i.test(el.type || "")));
  addEventListener("input", (e) => { if (typed(e.target)) setDirty(true); }, true);
  // A field whose type changes away from password (a show-password button) stays marked, so
  // the sleeping-tab record never keeps its text.
  try {
    new MutationObserver((rs) => { for (const r of rs) if (r.oldValue && r.oldValue.toLowerCase() === "password") r.target.setAttribute("data-onyx-pw", ""); })
      .observe(document, { attributes: true, attributeFilter: ["type"], attributeOldValue: true, subtree: true });
  } catch (_) {}
  // The link under the pointer, for the link status bar.
  let hovered = null;
  const hover = (h) => { if (h !== hovered) { hovered = h; post({ t: "hover", v: h }); } };
  addEventListener("mouseover", (e) => {
    const a = e.target && e.target.closest ? e.target.closest("a[href]") : null;
    hover(a ? a.href : null);
  }, true);
  addEventListener("mouseout", (e) => { if (!e.relatedTarget) hover(null); }, true);
  // A local page's link to another local file: WebKit refuses links out of the page's folder, so
  // the app loads the file with its own folder readable (the app checks the page is local).
  if (location.protocol === "file:") {
    addEventListener("click", (e) => {
      const a = e.target && e.target.closest ? e.target.closest("a[href]") : null;
      if (!a || e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey ||
          (a.target && a.target !== "_self") || a.hasAttribute("download") || !/^file:/i.test(a.href) ||
          a.href.split('#')[0] === location.href.split('#')[0]) return;
      e.preventDefault();
      post({ t: "file", v: a.href });
    }, false);
  }
  const icons = () => post({ t: "icons", v: [...document.querySelectorAll("link[rel*='icon' i]")].map((l) => ({
    href: l.href, rel: l.rel || "", sizes: l.getAttribute("sizes"), type: l.getAttribute("type"),
  })) });
  // A hidden page gets no animation frames, so it counts as painted at load.
  addEventListener("load", () => { if (document.hidden) paint(); else requestAnimationFrame(paint); icons(); });
  // What the user read (see the module comment).
  try {
    const BLOCKS = "p,li,blockquote,pre,dd,dt,figcaption,td,th,div";
    const INNER = "p,li,blockquote,pre,dd,dt,figcaption,td,th";
    const SKIP = "nav,header,footer,aside,form,button,[aria-hidden=true],[contenteditable],input,textarea,select,script,style,noscript";
    const HEADINGS = "h1,h2,h3,h4";
    const tidy = (s) => (s || "").replace(/\s+/g, " ").trim();
    const ownText = (el) => {
      let n = 0;
      for (const c of el.childNodes) if (c.nodeType === 3) n += c.data.trim().length;
      return n;
    };
    const need = (text) => Math.min(20000, Math.max(1500, text.split(" ").length * 100));
    const known = new WeakSet();
    const dwell = new WeakMap();
    const visible = new Set();
    const reading = new Set();
    let active = Date.now();
    let href = location.href;
    const io = new IntersectionObserver((entries) => {
      for (const e of entries) {
        const r = e.intersectionRect.height, h = e.boundingClientRect.height;
        if (e.isIntersecting && (r >= h * 0.5 || r >= innerHeight / 3)) visible.add(e.target);
        else visible.delete(e.target);
      }
    }, { threshold: [0, 0.25, 0.5, 0.75, 1] });
    const scan = () => {
      for (const el of document.querySelectorAll(BLOCKS)) {
        if (known.has(el)) continue;
        known.add(el);
        if (el.closest(SKIP)) continue;
        if (el.tagName === "DIV" ? ownText(el) < 80 : !!el.querySelector(INNER)) continue;
        io.observe(el);
      }
    };
    let scanQueued = false;
    new MutationObserver(() => {
      if (scanQueued) return;
      scanQueued = true;
      setTimeout(() => { scanQueued = false; scan(); }, 2000);
    }).observe(document.documentElement, { childList: true, subtree: true });
    const heading = (el) => {
      let found = null;
      for (const h of document.querySelectorAll(HEADINGS)) {
        if (h.compareDocumentPosition(el) & 4) found = h; else break;
      }
      const t = found ? tidy(found.innerText).slice(0, 200) : "";
      return t || null;
    };
    const flush = (url) => {
      if (document.querySelector("input[type=password i]")) { reading.clear(); return; }
      // Never-sent passages first, so blocks still being read can't starve new ones.
      const fresh = [], grown = [];
      for (const el of reading) {
        const d = dwell.get(el);
        if (!el.isConnected) reading.delete(el);
        if (!d) continue;
        if (d.text === undefined) d.text = tidy(el.innerText).slice(0, 2000);
        if (d.text.length < 40) { reading.delete(el); continue; }
        if (d.ms < need(d.text) || d.ms - d.sent < (d.sent ? 5000 : 1)) continue;
        (d.sent ? grown : fresh).push([el, d]);
      }
      const v = [];
      for (const [el, d] of fresh.concat(grown)) {
        if (v.length >= 40) break;
        d.sent = d.ms;
        v.push({ text: d.text, h: heading(el), ms: d.ms });
      }
      if (v.length) post({ t: "read", u: url, v });
    };
    const busy = () => { active = Date.now(); };
    for (const ev of ["scroll", "wheel", "mousemove", "keydown", "touchstart", "pointerdown"]) {
      addEventListener(ev, busy, { capture: true, passive: true });
    }
    setInterval(() => {
      if (location.href !== href) { flush(href); href = location.href; }
      if (document.visibilityState !== "visible" || !document.hasFocus() || Date.now() - active > 60000) return;
      for (const el of visible) {
        if (!el.isConnected) { visible.delete(el); continue; }
        const d = dwell.get(el) || { ms: 0, sent: 0 };
        d.ms += 1000;
        dwell.set(el, d);
        reading.add(el);
      }
    }, 1000);
    setInterval(() => flush(href), 10000);
    addEventListener("pagehide", () => flush(href));
    addEventListener("visibilitychange", () => { if (document.visibilityState !== "visible") flush(href); });
    if (document.readyState === "loading") addEventListener("DOMContentLoaded", scan); else scan();
  } catch (_) {}
})();"#;

/// Characters of page text the extractor returns at most (onyx-history's `PAGE_TEXT_CAP`).
#[cfg(test)]
pub(crate) const PAGE_TEXT_LIMIT: usize = 50 * 1024;

/// Evaluated in the main frame: the body's visible text, or `null` for a page with a password
/// field, a document that is not HTML (PDF, image) and an empty body. Capped in the script so
/// a huge page never crosses into the app whole.
pub(crate) const PAGE_TEXT: &str = r#"(() => {
  if (!/html/i.test(document.contentType || "")) return null;
  if (document.querySelector("input[type=password i]")) return null;
  const t = document.body ? document.body.innerText : "";
  if (!t || !t.trim()) return null;
  return t.slice(0, 51200);
})()"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_text_script_returns_null_for_password_page() {
        assert!(PAGE_TEXT.contains(r#"querySelector("input[type=password i]")) return null"#));
    }

    #[test]
    fn page_text_script_caps_length() {
        assert!(PAGE_TEXT.contains(&format!("slice(0, {PAGE_TEXT_LIMIT})")));
    }

    #[test]
    fn read_tracker_guards_are_in_the_script() {
        // Never from a password page, never from forms or navigation, batches of 40, text of 2000.
        assert!(SOURCE.contains(
            r#"if (document.querySelector("input[type=password i]")) { reading.clear(); return; }"#
        ));
        assert!(SOURCE.contains("nav,header,footer,aside,form,"));
        assert!(SOURCE.contains("v.length >= 40"));
        assert!(SOURCE.contains("slice(0, 2000)"));
        assert!(SOURCE.contains(r#"post({ t: "read", u: url, v })"#));
        assert!(SOURCE.contains("Date.now() - active > 60000"));
    }

    #[test]
    fn page_text_script_skips_non_html() {
        assert!(
            PAGE_TEXT.contains(r#"if (!/html/i.test(document.contentType || "")) return null"#)
        );
    }
}
