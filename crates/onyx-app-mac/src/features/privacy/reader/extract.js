// Runs in an isolated world on the page. Readability is defined above this line (inside the
// wrapper). Returns the article as JSON, or null when the page has none.
const clone = document.cloneNode(true);
const article = new Readability(clone, { charThreshold: 250, keepClasses: false }).parse();
if (!article || !article.content || article.length < 250) return null;
// The content comes from the page: keep markup, drop anything that can run or load a frame.
const parsed = new DOMParser().parseFromString("<!doctype html><body>" + article.content, "text/html");
parsed.querySelectorAll("script, style, link, meta, base, iframe, frame, object, embed, form, input, button, select, textarea, noscript")
  .forEach((n) => n.remove());
// Attributes that hold an address. One is kept only if it parses against the page's address as
// an http, https or mailto URL (the URL parser drops tabs and newlines, so "java<TAB>script:" is
// seen for what it is), and is then written back as the parsed, absolute address.
const URL_ATTRS = /^(href|src|srcset|poster|cite|longdesc|action|formaction|xlink:href|data|background|ping|usemap|manifest|codebase)$/i;
const safeUrl = (v) => {
  try {
    const u = new URL(v, location.href);
    return /^(https?|mailto):$/.test(u.protocol) ? u.href : null;
  } catch (_) { return null; }
};
parsed.querySelectorAll("*").forEach((n) => {
  for (const a of [...n.attributes]) {
    if (/^on/i.test(a.name) || /^srcset$/i.test(a.name)) { n.removeAttribute(a.name); continue; }
    if (URL_ATTRS.test(a.name)) {
      // An inline raster picture is allowed in <img src> only: not SVG (it can carry script), and
      // not in any other attribute (a link to a data: page).
      const inline = n.tagName === "IMG" && /^src$/i.test(a.name) && /^data:image\/(png|jpeg|gif|webp|avif)[;,]/i.test(a.value.replace(/[\t\n\r ]/g, ""));
      const ok = inline ? a.value.replace(/[\t\n\r]/g, "") : safeUrl(a.value);
      if (ok === null) n.removeAttribute(a.name); else n.setAttribute(a.name, ok);
    }
  }
  if (n.tagName === "A") { n.setAttribute("rel", "noopener noreferrer"); }
});
return JSON.stringify({
  title: article.title || document.title || "",
  byline: article.byline || "",
  site: article.siteName || location.hostname,
  lang: article.lang || document.documentElement.lang || "",
  dir: article.dir || document.dir || "",
  minutes: Math.max(1, Math.round(article.length / 1100)),
  content: parsed.body.innerHTML,
});
