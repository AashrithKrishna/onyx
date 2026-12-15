// Onyx password manager: the page side. Runs in the isolated "OnyxPasswords" world at document
// start in every frame. It reports form presence and field kinds, never values, except the one
// "save" message after a submit. The app takes the origin from WebKit, not from this script.
(() => {
  "use strict";
  if (!/^https?:$/.test(location.protocol) || location.origin === "null") return;
  if (globalThis.__onyxPw) return;
  const rnd = new Uint8Array(16);
  crypto.getRandomValues(rnd);
  const nonce = Array.from(rnd, (b) => b.toString(16).padStart(2, "0")).join("");
  const state = (globalThis.__onyxPw = { nonce });
  const O = location.origin;
  const post = (m) => {
    try {
      window.webkit.messageHandlers.onyxPasswords.postMessage(JSON.stringify(Object.assign({ o: O, n: nonce }, m)));
    } catch (_) {}
  };

  // Every element matching `sel`, including inside OPEN shadow roots (closed ones are unreachable).
  const deepAll = (sel, root = document, out = []) => {
    out.push(...root.querySelectorAll(sel));
    for (const el of root.querySelectorAll("*")) if (el.shadowRoot) deepAll(sel, el.shadowRoot, out);
    return out;
  };

  // Something a person can see and click: at least 8x8, opacity of at least a half all the way
  // up, on screen, not cut off by an overflow:hidden/clip ancestor, and not covered at its
  // centre. Limit: this only sees its own frame. A parent page can still make a cross-origin
  // iframe transparent or cover it; wantMenu() therefore also requires the field to lie fully
  // inside the frame viewport, and the app shows the frame's own origin in the menu.
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    if (!(r.width >= 8 && r.height >= 8)) return false;
    for (let n = el.parentElement || (el.getRootNode() || {}).host; n; n = n.parentElement || (n.getRootNode() || {}).host) {
      if (n === document.body || n === document.documentElement) break;
      const cs = getComputedStyle(n);
      if (/hidden|clip/.test(cs.overflowX + cs.overflowY)) {
        const a = n.getBoundingClientRect();
        if (Math.min(r.right, a.right) - Math.max(r.left, a.left) < 8 || Math.min(r.bottom, a.bottom) - Math.max(r.top, a.top) < 8) return false;
      }
    }
    if (getComputedStyle(el).visibility === "hidden") return false;
    let op = 1;
    for (let n = el; n && n.nodeType === 1; n = n.parentElement) op *= parseFloat(getComputedStyle(n).opacity);
    if (!(op >= 0.5)) return false;
    const cx = r.left + r.width / 2, cy = r.top + r.height / 2;
    if (cx < 0 || cy < 0 || cx > innerWidth || cy > innerHeight) return false;
    const root = el.getRootNode();
    const top = (root.elementFromPoint ? root : document).elementFromPoint(cx, cy);
    return !!top && (top === el || el.contains(top));
  };

  const ac = (el) => (el.getAttribute("autocomplete") || "").toLowerCase();
  const textLike = (el) => /^(text|email|tel|)$/i.test(el.getAttribute("type") || "");

  // The login-ish groups of the page: one per <form> (or the document for formless fields).
  const analyze = () => {
    const groups = new Map();
    const group = (el) => {
      const key = el.form || document;
      if (!groups.has(key)) groups.set(key, { form: el.form || null, pw: [], inputs: [] });
      return groups.get(key);
    };
    for (const el of deepAll("input")) {
      const t = (el.getAttribute("type") || "text").toLowerCase();
      if (t === "password") group(el).pw.push(el);
      else if (textLike(el)) group(el).inputs.push(el);
    }
    const out = [];
    for (const g of groups.values()) {
      const pw = g.pw.filter(visible);
      const all = deepAll("input", g.form || document).filter((e) => (e.form || null) === g.form);
      let kind, cur = [], nw = [];
      if (pw.length) {
        cur = pw.filter((e) => ac(e).includes("current-password"));
        nw = pw.filter((e) => ac(e).includes("new-password"));
        if (nw.length) kind = cur.length || pw.length > nw.length ? "change" : "new_password";
        else if (pw.length === 3) {
          // Current, new, new again: a change form that doesn't say so.
          kind = "change";
          cur = [pw[0]];
          nw = pw.slice(1);
        } else kind = pw.length >= 2 ? "new_password" : "login";
        if (kind === "login") cur = [pw[0]];
        if (kind === "new_password" && !nw.length) nw = pw;
        if (kind === "change" && !cur.length) cur = pw.filter((e) => !nw.includes(e)).slice(0, 1);
      } else {
        kind = "username_only";
      }
      let user = g.inputs.find((e) => /\b(username|email)\b/.test(ac(e)) && visible(e));
      if (!user && pw.length) {
        let prev = null;
        for (const e of all) {
          if (e === pw[0]) break;
          if (textLike(e) && visible(e)) prev = e;
        }
        user = prev;
      }
      if (kind === "username_only") {
        if (!user) user = g.inputs.find((e) => /^(user(name)?|email|login|identifier)$/i.test(e.name || e.id || "") && visible(e));
        if (!user) continue;
      }
      out.push({ kind, form: g.form, user: user || null, cur: cur[0] || null, nw: nw[0] || null, nwAll: nw, pw });
    }
    return out;
  };

  // Where a submit of `form` would go, as an origin, when that is not this page's own origin
  // (else ""). Uses the form's own `action` (already resolved against <base href>) through the
  // prototype getter, so a field named "action" cannot shadow it, and every button's
  // `formaction` (or only the submitter's, when it is known). Scheme and port count.
  const getter = (proto, name) => Object.getOwnPropertyDescriptor(proto, name).get;
  const formActionOf = getter(HTMLFormElement.prototype, "action");
  const formElements = getter(HTMLFormElement.prototype, "elements");
  const buttonAction = getter(HTMLButtonElement.prototype, "formAction");
  const inputAction = getter(HTMLInputElement.prototype, "formAction");
  const actionHost = (form, submitter) => {
    if (!form) return "";
    try {
      const urls = [formActionOf.call(form)];
      const withFormaction = submitter ? [submitter] : Array.from(formElements.call(form));
      for (const b of withFormaction) {
        if (!b.hasAttribute || !b.hasAttribute("formaction")) continue;
        if (b instanceof HTMLButtonElement) urls.push(buttonAction.call(b));
        else if (b instanceof HTMLInputElement) urls.push(inputAction.call(b));
      }
      for (const u of urls) {
        const x = new URL(u);
        if (/^https?:$/.test(x.protocol) && x.origin !== O) return x.origin;
      }
    } catch (_) {}
    return "";
  };

  // Form presence, deduplicated; sent again only when it changes.
  let lastSig = "[]";
  // A sign-in form the person has not been offered their saved login for yet (once per field).
  const offered = new WeakSet();
  const suggest = (groups) => {
    // (The self-test's window is always hidden: it sets `state.evenHidden` in this world.)
    if ((document.hidden && !state.evenHidden) || window !== top) return;
    for (const g of groups) {
      if (g.kind !== "login" && !(g.kind === "username_only" && g.user && /\busername\b/.test(ac(g.user)))) continue;
      const el = g.user && !g.user.value ? g.user : g.cur;
      if (!el || el.value || (g.cur && g.cur.value) || offered.has(el) || !visible(el)) continue;
      offered.add(el);
      return menuAt(el, el === g.user ? "user" : "pass", true);
    }
  };
  const menuAt = (el, f, auto) => {
    const r = el.getBoundingClientRect();
    if (r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight) return;
    const m = { t: "menu", f, x: r.left, y: r.top, w: r.width, h: r.height };
    if (auto) m.auto = true;
    post(m);
  };
  state.report = () => report();
  const report = () => {
    const groups = analyze();
    suggest(groups);
    const forms = groups.slice(0, 8).map((g) => ({
      k: g.kind, u: !!g.user, a: actionHost(g.form),
    }));
    const sig = JSON.stringify(forms);
    if (sig === lastSig) return;
    lastSig = sig;
    post({ t: "forms", forms });
  };
  let timer = 0;
  const later = () => { clearTimeout(timer); timer = setTimeout(report, 250); };
  new MutationObserver(later).observe(document, {
    childList: true, subtree: true, attributes: true,
    attributeFilter: ["style", "class", "hidden", "type", "autocomplete", "action", "formaction", "href"],
  });
  addEventListener("DOMContentLoaded", later);
  addEventListener("load", later);
  addEventListener("resize", later);
  document.addEventListener("visibilitychange", later);

  // A fill-menu request needs a person: a trusted pointer or key event just before, so a page's
  // own focus() (whose focus event the browser also marks trusted) does nothing.
  // (`state.lastUser` lives in the isolated world only; self-tests set it to stand in for a person.)
  state.lastUser = -1e9;
  let lastMenu = [null, 0];
  const mark = (e) => { if (e.isTrusted) state.lastUser = performance.now(); };
  const recent = () => performance.now() - state.lastUser < 1000;
  for (const t of ["pointerdown", "mousedown", "keydown", "touchstart", "click"]) addEventListener(t, mark, true);
  const fieldKind = (el) => {
    for (const g of analyze()) {
      if (el === g.user) return "user";
      if (el === g.cur) return "pass";
      if (g.nwAll.includes(el)) return "new_pass";
    }
    return null;
  };
  const wantMenu = (e) => {
    const el = e.composedPath()[0];
    if (!e.isTrusted || !(el instanceof HTMLInputElement)) return;
    if (e.type === "focusin" && !recent()) return;
    if (lastMenu[0] === el && performance.now() - lastMenu[1] < 400) return;
    const f = fieldKind(el);
    if (!f || !visible(el)) return;
    lastMenu = [el, performance.now()];
    menuAt(el, f);
  };
  addEventListener("focusin", wantMenu, true);
  addEventListener("click", wantMenu, true);

  // What to save from a group that is being submitted (values read now, before the page can
  // clear them).
  const collect = (g) => {
    const cap = (s) => (s && s.length <= 1024 ? s : "");
    if (g.kind === "username_only") return g.user && g.user.value ? { step: cap(g.user.value) } : null;
    // Two boxes with different text: the current password and the new one.
    if (g.kind === "new_password" && g.nwAll.length === 2) {
      const [a, b] = g.nwAll;
      const says = (e, re) => re.test(ac(e) + " " + e.name + " " + e.id);
      // (A new password and its mistyped repeat look the same: their names tell them apart.)
      const repeat = says(b, /confirm|verify|repeat|again|retype|re-?enter/i) || says(a, /new/i);
      if (a.value && b.value && a.value !== b.value && !repeat) return { u: cap(g.user && g.user.value), p: cap(b.value), op: cap(a.value), el: b };
    }
    // The new password and its repeat differ: one of them is a typing mistake.
    const typed = g.kind === "login" ? [] : g.nwAll.map((e) => e.value).filter(Boolean);
    if (typed.some((v) => v !== typed[0])) return null;
    const target = g.kind === "login" ? g.cur : g.nw;
    const p = cap(target && target.value);
    if (!p) return null;
    return { u: cap(g.user && g.user.value), p, op: g.kind === "change" ? cap(g.cur && g.cur.value) : "", el: target };
  };
  let lastSent = ["", 0];
  const send = (c) => {
    if (c.done) return;
    c.done = true;
    if (c.step !== undefined) return post({ t: "step", u: c.step });
    const key = c.u + "\0" + c.p;
    if (lastSent[0] === key && performance.now() - lastSent[1] < 2000) return;
    lastSent = [key, performance.now()];
    const m = { t: "save", u: c.u, p: c.p };
    if (c.op) m.op = c.op;
    post(m);
  };
  // An error a person can see: visible, and either an invalid field or a container with text
  // (an always-present empty error wrapper is not an error).
  const errorShown = () =>
    deepAll("[role=alert],[aria-invalid=true],.error,.errors,.alert-danger,[class*=error i]").some(
      (e) => visible(e) && (e.matches("[aria-invalid=true]") || (e.textContent || "").trim()),
    );
  // Watches still waiting. A login that navigates away (location.assign after the XHR, or a
  // hidden form POST) unloads the page before the observer sees the field go: on pagehide the
  // pending ones are sent unless an error shows.
  const pending = new Set();
  const leaving = () => {
    for (const c of pending) if (!c.done && !errorShown()) send(c);
    pending.clear();
  };
  // pagehide only: it fires when the new page commits. beforeunload fires before the
  // navigation is decided (a failed load or a cancelled leave keeps this page).
  addEventListener("pagehide", leaving);
  // A page that handled the submit itself (XHR/SPA): save only when the form goes away and no
  // error shows. Gives up after 10 s.
  const watch = (c, scope) => {
    let obs;
    const stop = () => { clearTimeout(t); obs.disconnect(); pending.delete(c); };
    const check = () => {
      if (c.done) return stop();
      if (errorShown()) { c.done = true; return stop(); }
      if (c.step === undefined ? !document.contains(c.el) || !visible(c.el) : !scope || !document.contains(scope) || !visible(scope)) {
        send(c);
        stop();
      }
    };
    obs = new MutationObserver(check);
    obs.observe(document, { childList: true, subtree: true, attributes: true });
    const t = setTimeout(stop, 10000);
    pending.add(c);
  };
  const finish = (c, scope, prevented) => {
    if (!c) return;
    if (!prevented) send(c);
    else watch(c, scope);
  };
  addEventListener("submit", (e) => {
    const form = e.target;
    if (!(form instanceof HTMLFormElement)) return;
    // requestSubmit() and button.click() make a "trusted" submit event too, so only a submit
    // right after a real pointer or key event can become a save candidate.
    if (!recent()) return;
    const g = analyze().find((x) => x.form === form);
    const c = g && collect(g);
    if (c) setTimeout(() => finish(c, g.user || c.el, e.defaultPrevented), 0);
  }, true);
  // Formless logins: a trusted click on a button, or Enter in the password field.
  const formless = (e) => {
    if (!e.isTrusted) return;
    // The cheap check first: looking for forms walks the whole page, and this sees every key.
    if (e.type === "keydown" ? e.key !== "Enter" : !(e.target.closest && e.target.closest("button,[type=submit],[role=button]"))) return;
    const g = analyze().find((x) => !x.form && x.kind !== "new_password" && x.pw.length);
    if (!g) return;
    if (e.type !== "keydown" || e.target === g.cur) {
      const c = collect(g);
      if (c) watch(c, null);
    }
  };
  state.formless = formless; // self-tests call it with a stand-in event; the page cannot reach this world
  addEventListener("click", formless, true);
  addEventListener("keydown", formless, true);

  // Filling, called only through the app's fill function (see fill.js). Fills visible login
  // fields of the first form that has one.
  const setv = (el, v) => {
    const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value").set.call(el, v);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  // Fills a generated password into the new-password fields of one form (sign-up or change).
  state.fillNew = (p, allowCross) => {
    const gs = analyze();
    const g = gs.find((x) => x.kind === "new_password" && x.nw && visible(x.nw)) || gs.find((x) => x.kind === "change" && x.nw && visible(x.nw));
    if (!g || !p) return { ok: false, reason: "no_form" };
    const ah = actionHost(g.form);
    if (ah && !allowCross) return { ok: false, reason: "action_host", action_host: ah };
    for (const e of g.nwAll) if (visible(e)) setv(e, p);
    return { ok: true, filled: ["pass"] };
  };
  state.fill = (u, p, allowCross) => {
    const g = analyze().find((x) => (x.kind === "login" || x.kind === "change") ? x.cur && visible(x.cur) : x.kind === "username_only");
    if (!g) return { ok: false, reason: "no_form" };
    const ah = actionHost(g.form);
    if (ah && !allowCross) return { ok: false, reason: "action_host", action_host: ah };
    const filled = [];
    if (g.user && u) { setv(g.user, u); filled.push("user"); }
    if (g.kind !== "username_only" && g.cur && p) { setv(g.cur, p); filled.push("pass"); }
    return { ok: filled.length > 0, filled, reason: filled.length ? undefined : "nothing" };
  };
})();
