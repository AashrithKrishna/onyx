// Onyx media controls. Written for Onyx after the ideas in Nook's MediaControlsManager (its source was not available here).
// Returns a string, or null when this frame has no media. Never throws.
(() => {
  try {
    const media = [...document.querySelectorAll("video, audio")].filter((m) => m.readyState > 0 || !m.paused);
    if (!media.length) return null;
    const playing = media.some((m) => !m.paused && !m.ended);
    const muted = media.every((m) => m.muted || m.volume === 0);
    const meta = navigator.mediaSession && navigator.mediaSession.metadata;
    const title = (meta && meta.title) || document.title || "";
    const artist = (meta && meta.artist) || "";
    const m = media.find((x) => !x.paused && !x.ended) || media[0];
    const duration = isFinite(m.duration) ? m.duration : 0;
    const has = (q) => !!document.querySelector(q);
    const canNext = has(".ytp-next-button, [data-testid='control-button-skip-forward'], button[aria-label*='Next' i], a[aria-label*='Next' i]");
    const canPrev = has(".ytp-prev-button, [data-testid='control-button-skip-back'], button[aria-label*='Previous' i]");
    return JSON.stringify({ title: String(title).slice(0, 200), artist: String(artist).slice(0, 200), time: m.currentTime || 0, duration, playing, muted, canNext, canPrev });
  } catch (_) { return null; }
})()
