// Onyx media controls. Written for Onyx after the ideas in Nook's MediaControlsManager (its source was not available here).
// Returns a string, or null when this frame has no media. Never throws.
(() => {
  try {
    const media = [...document.querySelectorAll("video, audio")].filter((m) => m.readyState > 0 || !m.paused);
    if (!media.length) return null;
    const playing = media.filter((m) => !m.paused && !m.ended);
    if (playing.length) { playing.forEach((m) => m.pause()); return "paused"; }
    media[0].play();
    return "playing";
  } catch (_) { return null; }
})()
