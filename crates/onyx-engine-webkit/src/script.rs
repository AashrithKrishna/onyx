//! The page script: reports first paint, whether a form has unsent input, and the page's icon
//! links, through the `onyx` message handler. Main frame only. Typed input marks the page
//! dirty until it navigates away: a submit may be cancelled or cover another form, so it
//! doesn't count as sent.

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
  // A field in a shadow tree (chat widgets) shows up as its host, which is no field itself: the
  // path names the real one, or for a closed tree the person's own input on a host counts.
  addEventListener("input", (e) => {
    const el = e.composedPath()[0] || e.target;
    if (typed(el) || (e.isTrusted && el && el.tagName && !/^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName))) setDirty(true);
  }, true);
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
    fn page_text_script_skips_non_html() {
        assert!(
            PAGE_TEXT.contains(r#"if (!/html/i.test(document.contentType || "")) return null"#)
        );
    }
}
