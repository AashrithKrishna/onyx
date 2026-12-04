// Onyx picture-in-picture picker. Written for Onyx after the idea in Nook's PiPManager (its
// source was not available here). __ACTION__ is rect, is, on, off or toggle; __SCREENED__ is
// true or false. Returns a string, or null when there is no video.
(() => {
  try {
    const all = [...document.querySelectorAll("video")];
    const visible = all
      .map((v) => ({ v, r: v.getBoundingClientRect() }))
      .filter(({ v, r }) => r.width > 0 && r.height > 0 && r.bottom > 0 && r.right > 0 &&
        r.top < innerHeight && r.left < innerWidth && getComputedStyle(v).visibility !== "hidden")
      .sort((a, b) => b.r.width * b.r.height - a.r.width * a.r.height);
    const inPip = all.some((v) => v.webkitPresentationMode === "picture-in-picture");
    const action = "__ACTION__";
    if (action === "is") return String(inPip);
    const best = visible[0];
    if (action === "rect") {
      if (!best) return null;
      const r = best.r;
      return JSON.stringify({ x: r.left, y: r.top, width: r.width, height: r.height });
    }
    // A video already in PiP is the one to act on, even if it is not the largest.
    const target = all.find((v) => v.webkitPresentationMode === "picture-in-picture") || (best && best.v);
    if (!target) return "false";
    const wantOn = action === "on" || (action === "toggle" && !inPip);
    if (wantOn) {
      if (__SCREENED__ && (target.disablePictureInPicture || target.hasAttribute("data-no-auto-pip") || window.__onyxRefusesAutoPip)) return "false";
      if (!target.webkitSupportsPresentationMode || !target.webkitSupportsPresentationMode("picture-in-picture")) return "false";
      target.webkitSetPresentationMode("picture-in-picture");
      return "true";
    }
    target.webkitSetPresentationMode("inline");
    return "false";
  } catch (_) { return "false"; }
})()
