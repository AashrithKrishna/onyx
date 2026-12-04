(() => {
  const MAX_CHARS = 20000, MAX_NODES = 1500;
  if (window.__onyxTr) window.__onyxTr.restore();
  const skip = /^(SCRIPT|STYLE|NOSCRIPT|TEXTAREA|CODE|PRE|SVG|IFRAME|OPTION)$/;
  const nodes = [], orig = [], texts = [];
  let chars = 0, truncated = false;
  const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT);
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    const el = n.parentElement;
    if (!el || skip.test(el.tagName)) continue;
    if (el.closest('[contenteditable=""],[contenteditable="true"],[translate="no"],.notranslate')) continue;
    const t = n.nodeValue.trim();
    if (!t || !/\p{L}/u.test(t)) continue;
    if (el.checkVisibility && !el.checkVisibility()) continue;
    if (chars + t.length > MAX_CHARS || nodes.length >= MAX_NODES) { truncated = true; break; }
    nodes.push(n); orig.push(n.nodeValue); texts.push(t); chars += t.length;
  }
  const bar = document.createElement("div");
  bar.setAttribute("role", "status");
  bar.style.cssText = "position:fixed;bottom:16px;left:50%;transform:translateX(-50%);z-index:2147483647;" +
    "font:13px -apple-system,system-ui,sans-serif;background:#1d1d1f;color:#fff;padding:8px 14px;" +
    "border-radius:999px;display:flex;gap:10px;align-items:center;box-shadow:0 2px 12px rgba(0,0,0,.3)";
  const label = document.createElement("span");
  label.textContent = "Translating with AI…";
  bar.append(label);
  const button = (text, aria, onclick) => {
    const b = document.createElement("button");
    b.textContent = text;
    b.setAttribute("aria-label", aria);
    b.style.cssText = "font:inherit;color:#8cc4ff;background:none;border:0;padding:0;cursor:pointer";
    b.addEventListener("click", onclick);
    return b;
  };
  document.documentElement.append(bar);
  const tr = {
    apply(list) {
      list.forEach((s, i) => {
        const n = nodes[i];
        if (!n || typeof s !== "string" || !s.trim()) return;
        const m = orig[i].match(/^(\s*)[\s\S]*?(\s*)$/);
        n.nodeValue = m[1] + s.trim() + m[2];
      });
    },
    done(failed) {
      label.textContent = failed
        ? "Translated by AI, but part of the page could not be translated"
        : truncated ? "Translated by AI (the first part of the page)" : "Translated by AI";
      bar.append(button("Show original", "Show original text", () => tr.restore()),
                 button("Dismiss", "Dismiss this note", () => bar.remove()));
    },
    restore() {
      nodes.forEach((n, i) => { n.nodeValue = orig[i]; });
      bar.remove();
      delete window.__onyxTr;
    },
  };
  window.__onyxTr = tr;
  return JSON.stringify({ texts, truncated });
})()
