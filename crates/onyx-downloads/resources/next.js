// Onyx media controls. Written for Onyx after the ideas in Nook's MediaControlsManager (its source was not available here).
// Returns a string, or null when this frame has no media. Never throws.
(() => {
  try {
    if (!document.querySelector("video, audio")) return null;
    const b = document.querySelector(".ytp-next-button, [data-testid='control-button-skip-forward'], button[aria-label*='Next' i], a[aria-label*='Next' i]");
    if (!b) return null;
    b.click();
    return "next";
  } catch (_) { return null; }
})()
