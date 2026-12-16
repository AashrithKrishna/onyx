// Runs the page script's reading tracker (src/script.rs, READ_SOURCE) against a fake page.
// `node crates/onyx-engine-webkit/tests/read_tracker.mjs` — exits non-zero on a failure.
// WebKit isn't needed: the tracker only uses the small DOM surface faked below.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";

const here = fileURLToPath(new URL(".", import.meta.url));
const rust = readFileSync(here + "../src/script.rs", "utf8");
const SOURCE = rust.split('pub(crate) const READ_SOURCE: &str = r#"')[1].split('"#;')[0];

// MARK: - A tiny DOM

class Text {
  constructor(data) { this.nodeType = 3; this.data = data; this.parent = null; }
}

class El {
  constructor(tag, attrs = {}) {
    this.nodeType = 1;
    this.tagName = tag.toUpperCase();
    this.attrs = attrs;
    this.childNodes = [];
    this.parent = null;
  }
  add(...kids) {
    for (const k of kids) {
      const n = typeof k === "string" ? new Text(k) : k;
      n.parent = this;
      this.childNodes.push(n);
    }
    return this;
  }
  get children() { return this.childNodes.filter((n) => n.nodeType === 1); }
  get innerText() {
    return this.childNodes.map((n) => (n.nodeType === 3 ? n.data : n.innerText)).join(" ");
  }
  get isContentEditable() { return "contenteditable" in this.attrs; }
  get isConnected() {
    let n = this;
    while (n.parent) n = n.parent;
    return n === doc.documentElement;
  }
  remove() { this.parent.childNodes = this.parent.childNodes.filter((n) => n !== this); this.parent = null; }
  matches(selectors) { return selectors.split(",").some((s) => matchOne(this, s.trim())); }
  closest(selectors) {
    for (let n = this; n; n = n.parent) if (n.nodeType === 1 && n.matches(selectors)) return n;
    return null;
  }
  descendants() {
    const out = [];
    const walk = (n) => { for (const c of n.children) { out.push(c); walk(c); } };
    walk(this);
    return out;
  }
  querySelector(s) { return this.descendants().find((e) => e.matches(s)) || null; }
  querySelectorAll(s) { return this.descendants().filter((e) => e.matches(s)); }
  compareDocumentPosition(other) {
    const order = [doc.documentElement, ...doc.documentElement.descendants()];
    return order.indexOf(other) > order.indexOf(this) ? 4 : 2;
  }
}

function matchOne(el, s) {
  const m = /^([a-z0-9]*)(?:\[([a-z-]+)(?:(\*?)=([a-z_-]+))?( i)?\])?$/i.exec(s);
  if (!m) throw new Error("selector not faked: " + s);
  const [, tag, attr, part, value] = m;
  if (tag && el.tagName !== tag.toUpperCase()) return false;
  if (attr) {
    if (!(attr in el.attrs)) return false;
    if (part) return String(el.attrs[attr]).toLowerCase().includes(value.toLowerCase());
    if (value !== undefined && String(el.attrs[attr]).toLowerCase() !== value.toLowerCase()) return false;
  }
  return true;
}

let doc;

// MARK: - The page's world

function page(build, { url = "https://a.test/article", gate = true } = {}) {
  const body = new El("body");
  const html = new El("html").add(body);
  doc = {
    documentElement: html,
    body,
    readyState: "complete",
    visibilityState: "visible",
    focused: true,
    contentType: "text/html",
    get hidden() { return this.visibilityState === "hidden"; },
    hasFocus() { return this.focused; },
    querySelector: (s) => html.querySelector(s),
    querySelectorAll: (s) => html.querySelectorAll(s),
  };
  build(body);
  let now = 1_000_000;
  const timers = [];
  const listeners = {};
  const posts = [];
  const observed = new Set();
  let ioCallback;
  const live = { io: false, mo: false };
  const g = {
    document: doc,
    location: { href: url },
    innerHeight: 800,
    window: { webkit: { messageHandlers: { onyxread: { postMessage: (m) => posts.push(JSON.parse(m)) } } } },
    addEventListener: (type, f) => { (listeners[type] ||= []).push(f); },
    requestAnimationFrame: () => 0,
    setInterval: (f, ms) => { const t = { f, ms, at: now + ms, every: true }; timers.push(t); return t; },
    clearInterval: (t) => { const i = timers.indexOf(t); if (i >= 0) timers.splice(i, 1); },
    setTimeout: (f, ms) => timers.push({ f, ms, at: now + ms, every: false }),
    IntersectionObserver: class {
      constructor(cb) { ioCallback = cb; live.io = true; }
      observe(el) { observed.add(el); }
      disconnect() { observed.clear(); live.io = false; }
    },
    MutationObserver: class { observe(_, o) { if (o && o.childList) { live.mo = true; this.reading = true; } } disconnect() { if (this.reading) live.mo = false; } },
    Date: { now: () => now },
  };
  new Function(...Object.keys(g), SOURCE)(...Object.values(g));
  if (gate) g.window.__onyxReading(true);
  const api = {
    live,
    timers: () => timers.filter((t) => t.every).length,
    gate: (v) => g.window.__onyxReading(v),
    posts,
    observed,
    doc,
    loc: g.location,
    /// Exactly `els` are on screen (each fully).
    show(...els) {
      ioCallback([...observed].map((el) => {
        const on = els.includes(el);
        return { target: el, isIntersecting: on, intersectionRect: { height: on ? 100 : 0 }, boundingClientRect: { height: 100 } };
      }));
    },
    /// Moves the clock, running due timers in order.
    advance(ms) {
      const end = now + ms;
      for (;;) {
        timers.sort((a, b) => a.at - b.at);
        const t = timers[0];
        if (!t || t.at > end) break;
        now = t.at;
        if (t.every) t.at += t.ms; else timers.shift();
        t.f();
      }
      now = end;
    },
    fire(type) { for (const f of listeners[type] || []) f({}); },
    reads() { return posts.filter((p) => p.t === "read").flatMap((p) => p.v.map((x) => ({ ...x, u: p.u }))); },
  };
  return api;
}

const words = (n, w = "word") => Array.from({ length: n }, (_, i) => `${w}${i}`).join(" ");

// MARK: - Tests

const tests = {
  "a paragraph on screen long enough is reported with its heading and address"() {
    let p;
    const t = page((body) => body.add(new El("h2").add("Results"), (p = new El("p").add(words(30)))));
    t.show(p);
    t.advance(10_000);
    const r = t.reads();
    assert.equal(r.length, 1);
    assert.equal(r[0].text, words(30));
    assert.equal(r[0].h, "Results");
    assert.equal(r[0].u, "https://a.test/article");
    assert.ok(r[0].ms >= 3000);
  },

  "a long paragraph needs more time (100 ms a word, at most 20 s)"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(150)))));
    t.show(p);
    t.advance(10_000);
    assert.equal(t.reads().length, 0, "150 words need 15 s");
    t.advance(10_000);
    assert.equal(t.reads().length, 1);
  },

  "nothing counts while the page is hidden, unfocused or the user is away"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20)))));
    t.show(p);
    t.doc.visibilityState = "hidden";
    t.advance(10_000);
    t.doc.visibilityState = "visible";
    t.doc.focused = false;
    t.advance(10_000);
    assert.equal(t.reads().length, 0);
    t.doc.focused = true;
    t.advance(70_000); // idle for over a minute by the end
    const firstMs = t.reads()[0]?.ms ?? 0;
    assert.ok(firstMs > 0 && firstMs <= 60_000, `dwell stops after a minute idle: ${firstMs}`);
    t.fire("scroll");
    t.advance(10_000);
    assert.ok(t.reads().at(-1).ms > firstMs, "activity resumes the count");
  },

  "navigation, forms, short text and wrapper blocks are skipped"() {
    let li, inner, nav, short, editable;
    const t = page((body) =>
      body.add(
        new El("nav").add((nav = new El("p").add(words(20, "menu")))),
        (short = new El("p").add("Too short to keep.")),
        (li = new El("li").add((inner = new El("p").add(words(20, "inner"))))),
        new El("div", { contenteditable: "" }).add((editable = new El("p").add(words(20, "draft")))),
      ),
    );
    assert.ok(!t.observed.has(nav) && !t.observed.has(li) && !t.observed.has(editable));
    t.show(inner, short);
    t.advance(10_000);
    assert.deepEqual(t.reads().map((r) => r.text), [words(20, "inner")]);
  },

  "a leaf div with enough of its own text counts, a layout div does not"() {
    let leaf, layout;
    const t = page((body) =>
      body.add((leaf = new El("div").add(words(20, "tweet"))), (layout = new El("div").add(new El("span").add(words(20))))),
    );
    assert.ok(t.observed.has(leaf));
    assert.ok(!t.observed.has(layout));
  },

  "a page with a password field reports nothing"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20))), new El("input", { type: "PASSWORD" })));
    t.show(p);
    t.advance(30_000);
    assert.equal(t.reads().length, 0);
  },

  "a page with a way to sign out reports nothing"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20))), new El("a", { href: "/account/Logout?x=1" })));
    t.show(p);
    t.advance(30_000);
    assert.equal(t.reads().length, 0);
  },

  "reported again only after 5 more seconds of reading"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20)))));
    t.show(p);
    t.advance(10_000);
    t.advance(10_000);
    t.advance(10_000);
    const r = t.reads();
    assert.equal(r.length, 3);
    assert.ok(r[1].ms - r[0].ms >= 5000 && r[2].ms - r[1].ms >= 5000);
    t.show();
    t.advance(20_000);
    assert.equal(t.reads().length, 3, "off screen: no new dwell, no new report");
  },

  "an address change without a load reports under the old address"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20)))));
    t.show(p);
    t.advance(4_000);
    t.loc.href = "https://a.test/next";
    t.advance(1_000);
    const r = t.reads();
    assert.equal(r.length, 1);
    assert.equal(r[0].u, "https://a.test/article");
  },

  "hiding the page sends what was read so far"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20)))));
    t.show(p);
    t.advance(4_000);
    t.doc.visibilityState = "hidden";
    t.fire("visibilitychange");
    assert.equal(t.reads().length, 1);
  },

  "at most 40 passages a message"() {
    const ps = [];
    const t = page((body) => { for (let i = 0; i < 60; i++) body.add(ps[ps.length] = new El("p").add(words(20, `p${i}x`))); });
    t.show(...ps);
    t.advance(10_000);
    const sizes = t.posts.filter((p) => p.t === "read").map((p) => p.v.length);
    assert.equal(sizes[0], 40);
    t.advance(10_000);
    const seen = new Set(t.reads().map((r) => r.text));
    assert.equal(seen.size, 60, "the 20 left over go out first next time, ahead of re-reports");
    const second = t.posts.filter((p) => p.t === "read")[1].v.map((x) => x.text);
    assert.ok(second.slice(0, 20).every((x) => x.includes("p4") || x.includes("p5")), "new ones lead the batch");
  },

  "off until the host turns it on: no timers, no observers, no reads"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20)))), { gate: false });
    assert.equal(t.timers(), 0);
    assert.ok(!t.live.io && !t.live.mo, "no observers");
    t.advance(60_000);
    assert.equal(t.reads().length, 0);
    assert.equal(t.gate(true), true);
    assert.equal(t.timers(), 2);
    t.fire("scroll");
    t.show(p);
    t.advance(10_000);
    assert.equal(t.reads().length, 1);
  },

  "turning it off stops the timers and observers and forgets what was counted"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20)))));
    t.show(p);
    t.advance(1_000);
    t.gate(false);
    assert.equal(t.timers(), 0);
    assert.ok(!t.live.io && !t.live.mo);
    t.advance(60_000);
    t.fire("pagehide");
    assert.equal(t.reads().length, 0, "nothing goes out once off");
  },

  "a hidden page has no timers or observers and posts nothing; showing it again resumes"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20)))));
    t.show(p);
    t.advance(1_000);
    t.doc.visibilityState = "hidden";
    t.fire("visibilitychange");
    assert.equal(t.timers(), 0);
    assert.ok(!t.live.io && !t.live.mo);
    const sent = t.posts.length;
    t.advance(120_000);
    assert.equal(t.posts.length, sent, "nothing posted while hidden");
    t.doc.visibilityState = "visible";
    t.fire("visibilitychange");
    assert.equal(t.timers(), 2);
    assert.ok(t.live.io && t.live.mo);
  },

  "a removed block stops counting"() {
    let p;
    const t = page((body) => body.add((p = new El("p").add(words(20)))));
    t.show(p);
    t.advance(1_000);
    p.remove();
    t.advance(20_000);
    assert.equal(t.reads().length, 0);
  },
};

let failed = 0;
for (const [name, f] of Object.entries(tests)) {
  try {
    f();
    console.log("ok   " + name);
  } catch (e) {
    failed++;
    console.log("FAIL " + name + "\n     " + (e.stack || e).toString().split("\n").slice(0, 3).join("\n     "));
  }
}
console.log(`${Object.keys(tests).length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
