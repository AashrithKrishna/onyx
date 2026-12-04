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
  let dirty = false;
  const setDirty = (v) => { if (v !== dirty) { dirty = v; post({ t: "dirty", v }); } };
  post({ t: "dirty", v: false });
  const typed = (el) => el && (el.isContentEditable ||
    (/^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName) && !/^(search|button|submit|reset|hidden)$/i.test(el.type || "")));
  addEventListener("input", (e) => { if (typed(e.target)) setDirty(true); }, true);
  const icons = () => post({ t: "icons", v: [...document.querySelectorAll("link[rel*='icon' i]")].map((l) => ({
    href: l.href, rel: l.rel || "", sizes: l.getAttribute("sizes"), type: l.getAttribute("type"),
  })) });
  // A hidden page gets no animation frames, so it counts as painted at load.
  addEventListener("load", () => { if (document.hidden) paint(); else requestAnimationFrame(paint); icons(); });
})();"#;
