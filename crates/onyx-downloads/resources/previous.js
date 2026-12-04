// Onyx media controls. Written for Onyx after the ideas in Nook's MediaControlsManager (its source was not available here).
// Returns a string, or null when this frame has no media. Never throws.
(() => {
  try {
    const m = document.querySelector("video, audio");
    if (!m) return null;
    const b = document.querySelector(".ytp-prev-button, [data-testid='control-button-skip-back'], button[aria-label*='Previous' i]");
    if (b) { b.click(); return "previous"; }
    // No previous-track button: restart the current one.
    m.currentTime = 0;
    return "restarted";
  } catch (_) { return null; }
})()
