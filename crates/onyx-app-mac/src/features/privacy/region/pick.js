// Runs in the page: draws a crosshair layer, then resolves with the rectangle the person
// dragged, or the element they clicked, in viewport pixels. Esc (or a second run) cancels.
document.querySelectorAll("[data-onyx-pick]").forEach((n) => n.remove());
return await new Promise((resolve) => {
  const mine = [];
  const make = (css) => {
    const n = document.createElement("div");
    n.setAttribute("data-onyx-pick", "");
    Object.assign(n.style, css);
    document.documentElement.appendChild(n);
    mine.push(n);
    return n;
  };
  const layer = make({ position: "fixed", left: "0", top: "0", right: "0", bottom: "0", zIndex: "2147483647", cursor: "crosshair", background: "rgba(0,0,0,0.10)" });
  const box = make({ position: "fixed", zIndex: "2147483647", border: "2px solid #3b82f6", background: "rgba(59,130,246,0.15)", pointerEvents: "none", display: "none", boxSizing: "border-box" });
  const tip = make({ position: "fixed", left: "50%", top: "12px", transform: "translateX(-50%)", zIndex: "2147483647", pointerEvents: "none", font: "13px -apple-system, system-ui, sans-serif", color: "#fff", background: "rgba(0,0,0,0.78)", padding: "6px 12px", borderRadius: "8px" });
  tip.textContent = "Drag to capture a region, click to capture an element, Esc to cancel";
  const show = (r) => {
    Object.assign(box.style, { display: "block", left: r.x + "px", top: r.y + "px", width: r.w + "px", height: r.h + "px" });
  };
  const elementAt = (x, y) => {
    for (const n of document.elementsFromPoint(x, y)) if (!mine.includes(n) && n !== document.documentElement && n !== document.body) return n;
    return document.body;
  };
  const rectOf = (el) => {
    const b = el.getBoundingClientRect();
    const x = Math.max(0, b.left), y = Math.max(0, b.top);
    return { x, y, w: Math.min(innerWidth, b.right) - x, h: Math.min(innerHeight, b.bottom) - y };
  };
  let start = null, dragging = false;
  const done = (r) => {
    removeEventListener("keydown", onKey, true);
    mine.forEach((n) => n.remove());
    // Two frames, so the layer is gone from the picture too; a hidden page gets no frames, so a
    // short timer answers as well.
    let sent = false;
    const send = () => { if (!sent) { sent = true; resolve(r && r.w >= 2 && r.h >= 2 ? r : null); } };
    requestAnimationFrame(() => requestAnimationFrame(send));
    setTimeout(send, 150);
  };
  const onKey = (e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); done(null); } };
  addEventListener("keydown", onKey, true);
  layer.addEventListener("mousedown", (e) => { e.preventDefault(); start = { x: e.clientX, y: e.clientY }; dragging = false; });
  layer.addEventListener("mousemove", (e) => {
    if (start) {
      if (Math.hypot(e.clientX - start.x, e.clientY - start.y) > 4) dragging = true;
      if (dragging) {
        show({ x: Math.min(start.x, e.clientX), y: Math.min(start.y, e.clientY), w: Math.abs(e.clientX - start.x), h: Math.abs(e.clientY - start.y) });
        return;
      }
    }
    show(rectOf(elementAt(e.clientX, e.clientY)));
  });
  layer.addEventListener("mouseup", (e) => {
    e.preventDefault();
    if (dragging) {
      done({ x: Math.min(start.x, e.clientX), y: Math.min(start.y, e.clientY), w: Math.abs(e.clientX - start.x), h: Math.abs(e.clientY - start.y) });
    } else {
      done(rectOf(elementAt(e.clientX, e.clientY)));
    }
  });
});
