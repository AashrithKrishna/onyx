// Links in the answer open as new tabs through the app; the page itself never navigates.
document.addEventListener("click", (e) => {
  const a = e.target.closest && e.target.closest("a[href]");
  if (!a) return;
  e.preventDefault();
  const href = a.getAttribute("href") || "";
  if (/^https?:\/\//i.test(href)) window.webkit.messageHandlers.onyx.postMessage(href);
});
