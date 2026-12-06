// Runs in an isolated world on the page. Readability is defined above this line (inside the
// wrapper). Returns the article as JSON, or null when the page has none.
const clone = document.cloneNode(true);
const article = new Readability(clone, { charThreshold: 250, keepClasses: false }).parse();
if (!article || !article.content || article.length < 250) return null;
// The content comes from the page: keep markup, drop anything that can run or load a frame.
const parsed = new DOMParser().parseFromString("<!doctype html><body>" + article.content, "text/html");
parsed.querySelectorAll("script, style, link, meta, base, iframe, frame, object, embed, form, input, button, select, textarea, noscript")
  .forEach((n) => n.remove());
parsed.querySelectorAll("*").forEach((n) => {
  for (const a of [...n.attributes]) {
    if (/^on/i.test(a.name) || (/^(href|src|srcset|xlink:href|action|formaction)$/i.test(a.name) && /^\s*(javascript|data:text\/html|vbscript):/i.test(a.value))) n.removeAttribute(a.name);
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
