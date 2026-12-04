// Onyx media controls. Written for Onyx after the ideas in Nook's MediaControlsManager (its source was not available here).
// Returns a string, or null when this frame has no media. Never throws.
(() => {
  try {
    const media = [...document.querySelectorAll("video, audio")].filter((m) => m.readyState > 0 || !m.paused);
    if (!media.length) return null;
    const mute = !media.every((m) => m.muted);
    media.forEach((m) => { m.muted = mute; });
    return mute ? "muted" : "unmuted";
  } catch (_) { return null; }
})()
