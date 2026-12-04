// Reports what the content script saw into the DOM so the host can read it.
(async () => {
  const out = { cookie: document.cookie, prev: null, err: null };
  try {
    const got = await chrome.storage.local.get("marker");
    out.prev = got.marker ?? null;
    if (document.cookie) await chrome.storage.local.set({ marker: document.cookie });
  } catch (e) {
    out.err = String(e);
  }
  document.documentElement.dataset.onyxSpike = JSON.stringify(out);
})();
