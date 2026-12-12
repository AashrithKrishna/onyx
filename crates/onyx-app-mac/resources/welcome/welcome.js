/* Onyx welcome tour. Plain DOM, no libraries, no network. Talks to the app only through
   window.webkit.messageHandlers.onyx (see onyx-onboarding's msg.rs for the message set) and
   window.onyxNative.receive. */
"use strict";

const $ = (s) => document.querySelector(s);
const $$ = (s) => [...document.querySelectorAll(s)];
function send(m) {
  try { window.webkit.messageHandlers.onyx.postMessage(JSON.stringify(m)); } catch (_) { /* not in Onyx */ }
}

/* ================= themes (no pink, ever) ================= */
const THEMES = [
  ["teal", "Teal", "#0f3b40", "#1d5a52", "#2a6f6a", "#7fd1c4"],
  ["forest", "Forest", "#14261a", "#2c4a2a", "#5a6b2f", "#b9d27a"],
  ["ember", "Ember", "#2a1407", "#6b3410", "#a0611a", "#f2b45a"],
  ["midnight", "Midnight", "#0b1324", "#14305a", "#1f5b86", "#8cc4f0"],
  ["graphite", "Graphite", "#121314", "#26292b", "#3a3f42", "#c9ced1"],
  ["ocean", "Ocean", "#06222e", "#0d4a5e", "#1f7f8c", "#8fe0e6"],
];
let theme = THEMES[0];
const R = document.documentElement;
const hex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255);
function applyTheme(t) {
  theme = t;
  R.style.setProperty("--g1", t[2]); R.style.setProperty("--g2", t[3]);
  R.style.setProperty("--g3", t[4]); R.style.setProperty("--hi", t[5]);
  targetCols = moodCols(cur);
}
/* Each scene shifts the hue gently around the chosen theme. */
function moodCols(i) {
  const T = theme;
  if (i === 0) return [[0.012, 0.016, 0.02], hex(T[2]).map((v) => v * 0.55), hex(T[3]).map((v) => v * 0.6), hex(T[5]).map((v) => v * 0.5)];
  const alt = THEMES[(THEMES.indexOf(T) + (i % 3 === 2 ? 3 : 0)) % THEMES.length];
  const k = i === 9 ? 1.15 : 1;
  return [hex(T[2]).map((v) => v * 0.7), hex(T[3]).map((v) => v * k), hex(i % 3 === 1 ? alt[4] : T[4]).map((v) => v * k), hex(T[5])];
}

/* ================= reduced motion ================= */
let reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
function setReduce(v) { reduce = reduce || v; document.body.classList.toggle("reduce", reduce); }

/* ================= WebGL flowing background ================= */
const fx = $("#fx");
const gl = fx.getContext("webgl", { antialias: false, premultipliedAlpha: false });
const VS = "attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}";
const FS = `precision highp float;uniform vec2 res;uniform float t,warp;uniform vec2 m,spot;uniform float lit;uniform vec3 c0,c1,c2,c3;
float h(vec2 p){return fract(sin(dot(p,vec2(127.1,311.7)))*43758.5453);}
float n(vec2 p){vec2 i=floor(p),f=fract(p);vec2 u=f*f*(3.-2.*f);return mix(mix(h(i),h(i+vec2(1,0)),u.x),mix(h(i+vec2(0,1)),h(i+vec2(1,1)),u.x),u.y);}
float fbm(vec2 p){float v=0.,a=.5;mat2 r=mat2(.8,.6,-.6,.8);for(int i=0;i<5;i++){v+=a*n(p);p=r*p*2.02;a*=.5;}return v;}
void main(){vec2 p=(gl_FragCoord.xy-.5*res)/res.y;
 p+=m*.06;float tt=t*.045;
 vec2 c=p;float r0=length(c);p*=1.+warp*.9*r0;p+=normalize(c+1e-4)*warp*.15*sin(t*3.);
 vec2 q=vec2(fbm(p*1.6+vec2(0.,tt)),fbm(p*1.6+vec2(5.2,1.3)-tt));
 vec2 r=vec2(fbm(p*1.6+3.5*q+vec2(1.7,9.2)+tt*.7),fbm(p*1.6+3.5*q+vec2(8.3,2.8)-tt*.6));
 float f=fbm(p*1.6+3.*r);
 vec3 col=mix(c0,c1,smoothstep(.15,.75,f));
 col=mix(col,c2,smoothstep(.45,1.,length(q))*.85);
 float fil=pow(abs(sin((p.x*1.3+p.y*.7)*6.+f*9.+tt*4.)),38.)*smoothstep(.3,.8,f);
 col+=c3*fil*.55;
 col+=c3*pow(f,5.)*.6;
 float streak=pow(max(0.,1.-abs(p.y+p.x*.35-.1+sin(t*.12)*.2)*2.2),18.)*.18;col+=c3*streak;
 col+=c3*.10*exp(-length(p-spot)*2.6);
 col*=1.-.55*smoothstep(.45,1.25,r0);
 col+=warp*.25*vec3(1.)*pow(max(0.,1.-r0),3.);
 gl_FragColor=vec4(col*lit,1.);}`;
const U = {};
if (gl) {
  const sh = (ty, s) => { const o = gl.createShader(ty); gl.shaderSource(o, s); gl.compileShader(o); return o; };
  const prog = gl.createProgram();
  gl.attachShader(prog, sh(gl.VERTEX_SHADER, VS)); gl.attachShader(prog, sh(gl.FRAGMENT_SHADER, FS));
  gl.linkProgram(prog); gl.useProgram(prog);
  const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const loc = gl.getAttribLocation(prog, "p"); gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
  for (const k of ["res", "t", "warp", "m", "spot", "lit", "c0", "c1", "c2", "c3"]) U[k] = gl.getUniformLocation(prog, k);
}
let burst = 0, cols = moodCols(0), targetCols = cols, warp = 0, warpT = 0;
function lerpCols(dt) { cols = cols.map((c, i) => c.map((v, j) => v + (targetCols[i][j] - v) * Math.min(1, dt * 1.6))); }
function kick(w) { if (!reduce) warpT = w; }

/* ================= dust and bokeh parallax ================= */
const dust = $("#dust"), dc = dust.getContext("2d");
const P = [...Array(150)].map(() => ({ x: Math.random(), y: Math.random(), z: Math.random() ** 2, tw: Math.random() * 6 }));
const B = [...Array(9)].map(() => ({ x: Math.random(), y: Math.random(), r: 60 + Math.random() * 140, z: 0.6 + Math.random() * 0.4 }));

/* ================= foreground glass shards ================= */
const SH = [[8, 18, 150, 0.9], [84, 12, 110, 0.7], [78, 72, 190, 1], [12, 76, 120, 0.8], [48, 88, 80, 0.5], [92, 44, 70, 0.6]].map(([x, y, s, z]) => {
  const d = document.createElement("div"); d.className = "shard";
  d.style.cssText = `left:${x}%;top:${y}%;width:${s}px;height:${s * 0.8}px;opacity:0`;
  $("#shards").appendChild(d);
  return { d, x, y, z, r: Math.random() * 360 };
});

/* ================= the Kintsugi O, in 3D ================= */
function drawEmblem(el, t, mx, my, expo = 1) {
  if (!el) return;
  const sway = reduce ? 0 : Math.sin(t * 0.0004) * 7;
  const bob = reduce ? 0 : Math.sin(t * 0.0011) * 6;
  el.style.transform = `translateY(${bob}px) rotateX(${8 - my * 22 + sway * 0.4}deg) rotateY(${mx * 30 + sway}deg)`;
  el.style.setProperty("--glint", `${120 - ((t * 0.012) % 260) + mx * 40}%`);
  el.style.opacity = expo;
}

/* ================= ambient music (Web Audio, generated, melancholy) ================= */
const Music = {
  ctx: null, on: false, master: null,
  start() {
    if (this.ctx) { this.setOn(true); return; }
    const Ctx = window.AudioContext || window.webkitAudioContext;
    if (!Ctx) return;
    const C = new Ctx(); this.ctx = C;
    this.master = C.createGain(); this.master.gain.value = 0; this.master.connect(C.destination);
    const comp = C.createDynamicsCompressor(); comp.connect(this.master); this.out = comp;
    const rv = C.createConvolver(), len = C.sampleRate * 6, ir = C.createBuffer(2, len, C.sampleRate);
    for (let ch = 0; ch < 2; ch++) { const d = ir.getChannelData(ch); for (let i = 0; i < len; i++) d[i] = (Math.random() * 2 - 1) * Math.pow(1 - i / len, 2.6); }
    rv.buffer = ir;
    this.rv = C.createGain(); this.rv.gain.value = 0.8; this.rv.connect(rv); rv.connect(comp);
    this.dly = C.createDelay(1); this.dly.delayTime.value = 0.61;
    const fb = C.createGain(); fb.gain.value = 0.32; this.dly.connect(fb); fb.connect(this.dly); this.dly.connect(this.rv); this.dly.connect(comp);
    this.filt = C.createBiquadFilter(); this.filt.type = "lowpass"; this.filt.frequency.value = 560; this.filt.Q.value = 0.7;
    this.filt.connect(comp); this.filt.connect(this.rv);
    const lfo = C.createOscillator(), lg = C.createGain(); lfo.frequency.value = 0.03; lg.gain.value = 160; lfo.connect(lg); lg.connect(this.filt.frequency); lfo.start();
    // D minor 9, B-flat major 7, G minor 9, A suspended: slow and a little sad.
    this.chords = [[50, 57, 60, 64, 65], [46, 53, 57, 62, 65], [43, 50, 57, 58, 62], [45, 52, 57, 59, 64]];
    this.ci = 0; this.voices = [];
    this.playChord(); this.chordT = setInterval(() => this.playChord(), 12000);
    this.bellT = setInterval(() => this.bell(), 2600);
    this.bed(); this.setOn(true);
  },
  f(m) { return 440 * Math.pow(2, (m - 69) / 12); },
  playChord() {
    const C = this.ctx, t = C.currentTime, ch = this.chords[this.ci++ % 4];
    this.voices.forEach((v) => { v.g.gain.cancelScheduledValues(t); v.g.gain.setTargetAtTime(0, t, 2.8); v.o.forEach((o) => o.stop(t + 14)); });
    this.voices = [];
    ch.forEach((m, k) => {
      const g = C.createGain(); g.gain.value = 0; g.gain.setTargetAtTime(k === 0 ? 0.05 : 0.026, t, 3.5); g.connect(this.filt);
      const os = [-5, 5].map((dt) => { const o = C.createOscillator(); o.type = k === 0 ? "sine" : "triangle"; o.frequency.value = this.f(m + (k === 0 ? -12 : 0)); o.detune.value = dt; o.connect(g); o.start(t); return o; });
      this.voices.push({ g, o: os });
    });
    const sub = C.createOscillator(), sg = C.createGain(); sub.type = "sine"; sub.frequency.value = this.f(ch[0] - 24);
    sg.gain.value = 0; sg.gain.setTargetAtTime(0.045, t, 2.5); sg.gain.setTargetAtTime(0, t + 9, 2); sub.connect(sg); sg.connect(this.out); sub.start(t); sub.stop(t + 16);
    if (Math.random() < 0.5) [81, 77, 74].forEach((m, i) => setTimeout(() => this.bell(m, 0.02), 2500 + i * 1100));
  },
  bed() {
    const C = this.ctx, len = C.sampleRate * 4, b = C.createBuffer(1, len, C.sampleRate), d = b.getChannelData(0);
    let l = 0; for (let i = 0; i < len; i++) { l = (l + 0.02 * (Math.random() * 2 - 1)) / 1.02; d[i] = l * 3.2; }
    const s = C.createBufferSource(); s.buffer = b; s.loop = true;
    const lp = C.createBiquadFilter(); lp.type = "lowpass"; lp.frequency.value = 900;
    const g = C.createGain(); g.gain.value = 0.016; s.connect(lp); lp.connect(g); g.connect(this.out); s.start();
  },
  bell(m, vel = 0.05) {
    if (!this.ctx || !this.on) return;
    const C = this.ctx, t = C.currentTime, sc = [69, 72, 74, 77, 79, 81];
    const note = m ?? sc[Math.floor(Math.random() * sc.length)];
    if (m == null && Math.random() < 0.55) return;
    if (m == null) vel = 0.028;
    const o = C.createOscillator(), o2 = C.createOscillator(), g = C.createGain();
    o.type = "sine"; o2.type = "triangle"; o.frequency.value = this.f(note); o2.frequency.value = this.f(note) * 2.01;
    g.gain.setValueAtTime(0, t); g.gain.linearRampToValueAtTime(vel, t + 0.02); g.gain.exponentialRampToValueAtTime(0.0001, t + 4.2);
    const g2 = C.createGain(); g2.gain.value = 0.08; o.connect(g); o2.connect(g2); g2.connect(g); g.connect(this.dly); g.connect(this.out);
    o.start(t); o2.start(t); o.stop(t + 4.5); o2.stop(t + 4.5);
  },
  whoosh() {
    if (!this.ctx || !this.on || reduce) return;
    const C = this.ctx, t = C.currentTime, len = C.sampleRate * 1.4, b = C.createBuffer(1, len, C.sampleRate), d = b.getChannelData(0);
    for (let i = 0; i < len; i++) d[i] = Math.random() * 2 - 1;
    const s = C.createBufferSource(); s.buffer = b;
    const bp = C.createBiquadFilter(); bp.type = "bandpass"; bp.Q.value = 1.4;
    bp.frequency.setValueAtTime(220, t); bp.frequency.exponentialRampToValueAtTime(1600, t + 0.6); bp.frequency.exponentialRampToValueAtTime(500, t + 1.3);
    const g = C.createGain(); g.gain.setValueAtTime(0, t); g.gain.linearRampToValueAtTime(0.04, t + 0.4); g.gain.exponentialRampToValueAtTime(0.0001, t + 1.35);
    s.connect(bp); bp.connect(g); g.connect(this.out); g.connect(this.rv); s.start(t); s.stop(t + 1.4);
  },
  chime() { [0, 3, 7, 10].forEach((s, i) => setTimeout(() => this.bell(74 + s, 0.032), i * 170)); },
  tick() { this.bell(93, 0.007); },
  setOn(v) {
    this.on = v;
    const b = $("#mute");
    b.classList.toggle("muted", !v); b.setAttribute("aria-label", v ? "Music on" : "Music off"); b.setAttribute("aria-pressed", String(v));
    if (!this.ctx) return;
    const t = this.ctx.currentTime;
    this.master.gain.cancelScheduledValues(t);
    this.master.gain.setTargetAtTime(v ? 0.4 : 0, t, v ? 2.2 : 0.25);
    if (v) this.ctx.resume();
  },
};
$("#mute").addEventListener("click", () => { if (Music.ctx) Music.setOn(!Music.on); else Music.start(); });

/* ================= headings split into letters ================= */
$$("[data-split]").forEach((h) => {
  let i = 0;
  const text = h.textContent;
  h.innerHTML = text.split(" ").map((w) => '<span aria-hidden="true" style="display:inline-block;white-space:nowrap">' +
    [...w].map((ch) => `<span class="ch" style="--i:${i++}">${ch}</span>`).join("") + "</span>").join(" ");
  h.setAttribute("aria-label", text);
});

/* ================= main loop ================= */
let mx = 0, my = 0, smx = 0, smy = 0, last = 0;
addEventListener("pointermove", (e) => {
  mx = e.clientX / innerWidth - 0.5; my = e.clientY / innerHeight - 0.5;
  if (reduce) return;
  const bw = $("#bigwin");
  if (SC[cur].dataset.name === "theme") {
    bw.style.transform = `rotateX(${12 - my * 16}deg) rotateY(${-18 + mx * 26}deg)`;
    bw.style.setProperty("--gx", 50 + mx * 80 + "%"); bw.style.setProperty("--gy", 40 + my * 80 + "%");
  }
  $$(".scene.on .demo").forEach((d) => (d.style.transform = `perspective(1300px) rotateY(${-10 + mx * 10}deg) rotateX(${6 - my * 8}deg)`));
});
function frame(t) {
  const dt = Math.min(0.05, (t - last) / 1000 || 0); last = t;
  smx += (mx - smx) * 0.05; smy += (my - smy) * 0.05;
  const W = innerWidth, H = innerHeight, dpr = Math.min(1.5, devicePixelRatio || 1);
  lerpCols(dt);
  const lit = reduce ? 1 : Math.min(1, Math.pow(t / 2800, 1.6));
  warp += (warpT - warp) * Math.min(1, dt * 5); warpT *= Math.pow(0.02, dt);
  if (gl) {
    const w = Math.round(W * dpr * 0.6), h = Math.round(H * dpr * 0.6);
    if (fx.width !== w) { fx.width = w; fx.height = h; gl.viewport(0, 0, w, h); }
    gl.uniform2f(U.res, w, h); gl.uniform1f(U.t, reduce ? 10 : t / 1000); gl.uniform1f(U.warp, warp);
    gl.uniform2f(U.m, smx, -smy); gl.uniform2f(U.spot, (smx * W) / H, -smy); gl.uniform1f(U.lit, lit);
    ["c0", "c1", "c2", "c3"].forEach((k, i) => gl.uniform3fv(U[k], cols[i]));
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
  if (dust.width !== Math.round(W * dpr)) { dust.width = W * dpr; dust.height = H * dpr; }
  dc.setTransform(dpr, 0, 0, dpr, 0, 0); dc.clearRect(0, 0, W, H);
  const hi = theme[5];
  for (const b of B) {
    const x = (b.x * W - smx * 160 * b.z + W) % W, y = (b.y * H - smy * 120 * b.z + H) % H;
    const g = dc.createRadialGradient(x, y, 0, x, y, b.r); g.addColorStop(0, hi + "22"); g.addColorStop(1, hi + "00");
    dc.fillStyle = g; dc.beginPath(); dc.arc(x, y, b.r, 0, 7); dc.fill();
  }
  for (const p of P) {
    if (!reduce) { p.y -= (0.004 + p.z * 0.02) * dt * (1 + warp * 30); if (p.y < 0) p.y += 1; }
    const x = (p.x * W - smx * (30 + p.z * 220) + W * 2) % W, y = (p.y * H - smy * (20 + p.z * 160) + H * 2) % H;
    const a = (0.25 + 0.55 * p.z) * (0.6 + 0.4 * Math.sin(t / 900 + p.tw));
    dc.fillStyle = `rgba(255,255,255,${a})`;
    const r = 0.4 + p.z * 1.8;
    if (warp > 0.05) { dc.strokeStyle = dc.fillStyle; dc.lineWidth = r; dc.beginPath(); dc.moveTo(x, y); dc.lineTo(x + (x - W / 2) * warp * 0.08, y + (y - H / 2) * warp * 0.08); dc.stroke(); }
    else { dc.beginPath(); dc.arc(x, y, r, 0, 7); dc.fill(); }
  }
  burst *= Math.pow(0.25, dt);
  for (const s of SH) {
    s.d.style.transform = `translate3d(${-smx * 180 * s.z + (s.x - 50) * burst * 16}px,${-smy * 140 * s.z + (reduce ? 0 : Math.sin(t / 2400 + s.r) * 10) + (s.y - 50) * burst * 12}px,0) rotate(${s.r + (reduce ? 0 : (t / 300) * s.z * 0.2)}deg) rotateY(${smx * 30}deg)`;
  }
  const name = SC[cur].dataset.name;
  if (name === "hello") drawEmblem($("#emblem"), t, smx, smy, lit);
  if (name === "done") drawEmblem($("#emblem2"), t, smx, smy);
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);

/* ================= flow ================= */
const SC = $$(".scene");
let cur = 0;
const ORDER = SC.map((s) => s.dataset.name);
const caps = { bitwarden: false, extensions: false };
let replay = false;
const dots = $("#dots");
SC.slice(1, -1).forEach(() => dots.appendChild(document.createElement("i")));
const gates = { spaces: "tSpace", search: "tSearch", sleep: "tSleep", peek: "tPeek" };
let showTimer = 0, busyUntil = 0, importing = false;

/* Scenes the tour visits: extras needs Bitwarden; a replay skips the import. */
function visits(i) {
  const n = ORDER[i];
  if (n === "extras" && !caps.bitwarden) return false;
  if (n === "import" && replay) return false;
  if (n === "extensions" && !caps.extensions) return false;
  return true;
}
function step(from, dir) {
  let i = from + dir;
  while (i > 0 && i < SC.length - 1 && !visits(i)) i += dir;
  return i;
}

function show(i, dir = 1, tell = true) {
  const now = performance.now();
  if (i < 0 || i >= SC.length || i === cur || (!reduce && now < busyUntil)) return;
  busyUntil = now + 650;
  clearTimeout(showTimer);
  SC.forEach((s, k) => {
    if (k !== i && s.classList.contains("on")) {
      s.classList.remove("on"); s.classList.add("out"); s.inert = true;
      setTimeout(() => s.classList.remove("out"), reduce ? 0 : 1000);
    }
  });
  cur = i; targetCols = moodCols(i);
  const name = ORDER[i];
  if (name === "done") { burst = reduce ? 0 : 1.3; setTimeout(() => Music.chime(), 500); }
  kick(dir > 0 ? 1 : 0.5); Music.whoosh();
  const enter = () => {
    SC.forEach((s) => { if (s !== SC[cur]) s.classList.remove("on"); });
    const s = SC[cur]; s.classList.remove("out"); s.classList.add("on"); s.inert = false;
    const h = s.querySelector("h1,h2"); if (h) h.focus({ preventScroll: true });
  };
  if (reduce) enter(); else showTimer = setTimeout(enter, 220);
  const mid = i > 0 && i < SC.length - 1;
  $("#foot").classList.toggle("on", mid); dots.classList.toggle("on", mid);
  $("#skipAll").style.opacity = i === 0 ? 0 : 1;
  [...dots.children].forEach((d, k) => d.classList.toggle("on", k === i - 1));
  SH.forEach((s, k) => (s.d.style.opacity = i === 0 ? 0 : k % 2 === i % 2 ? 1 : 0.55));
  const stops = SC.map((_, k) => k).filter((k) => k > 0 && k < SC.length - 1 && visits(k));
  $("#status").textContent = mid ? `Step ${stops.indexOf(i) + 1} of ${stops.length}` : "";
  updateNext();
  if (name === "import") enterImport();
  if (tell) send({ type: "goto", scene: name });
}
function updateNext() {
  const g = gates[ORDER[cur]];
  const next = $("#next");
  next.textContent = g && !$("#" + g).classList.contains("done") ? "Skip this lesson" : step(cur, 1) === SC.length - 1 ? "Finish" : "Continue";
  next.disabled = importing;
  $("#back").disabled = importing || step(cur, -1) < 1;
}

let begun = false;
$("#begin").addEventListener("click", () => {
  if (begun) return;
  begun = true;
  Music.start();
  if (reduce) return show(step(0, 1));
  SC[0].classList.add("diving"); kick(0.6);
  setTimeout(() => { kick(1.8); $("#flash").classList.add("go"); }, 650);
  setTimeout(() => show(step(0, 1)), 900);
});
$("#next").addEventListener("click", () => show(step(cur, 1)));
$("#back").addEventListener("click", () => { const i = step(cur, -1); if (i >= 1) show(i, -1); });
function finish(skipped) {
  if (!$("#leave")) { const d = document.createElement("div"); d.id = "leave"; document.body.appendChild(d); void d.offsetWidth; }
  document.body.classList.add("leaving");
  send({ type: "finish", skipped });
}
$("#skipAll").addEventListener("click", () => finish(true));
$("#startBrowsing").addEventListener("click", () => finish(false));
$("#makeDefault").addEventListener("click", () => send({ type: "setDefaultBrowser" }));
addEventListener("keydown", (e) => {
  const mid = cur > 0 && cur < SC.length - 1;
  const onButton = ["BUTTON", "A", "INPUT"].includes(document.activeElement.tagName);
  if (e.key === "Enter" && mid && !onButton && !$("#next").disabled) show(step(cur, 1));
  if (e.key === "ArrowRight" && mid && !e.altKey && !onButton && !$("#next").disabled) show(step(cur, 1));
  if (e.key === "ArrowLeft" && cur > 1 && !e.altKey && !onButton && !$("#back").disabled) { const i = step(cur, -1); if (i >= 1) show(i, -1); }
});

function done(id, tell) {
  const el = $("#" + id);
  if (el.classList.contains("done")) return;
  el.classList.add("done");
  Music.chime(); kick(0.35); updateNext();
  if (tell) send({ type: "markLesson", lesson: Object.keys(gates).find((k) => gates[k] === id) });
}

/* Single-choice groups. */
function pick(group, b) { [...group.children].forEach((x) => x.setAttribute("aria-pressed", String(x === b))); Music.tick(); }
$$(".preset").forEach((b) => b.addEventListener("click", () => { pick(b.parentElement, b); send({ type: "applyPreset", preset: b.dataset.preset }); }));
$$("#appearance button").forEach((b) => b.addEventListener("click", () => { pick(b.parentElement, b); send({ type: "setAppearance", appearance: b.dataset.appearance }); }));
const FONTS = { system: "var(--sans)", "helvetica-neue": '"Helvetica Neue",sans-serif', "avenir-next": '"Avenir Next",sans-serif', georgia: "Georgia,serif" };
$$("#fonts button").forEach((b) => b.addEventListener("click", () => {
  pick(b.parentElement, b); document.body.style.fontFamily = FONTS[b.dataset.font];
  send({ type: "setFont", font: b.dataset.font });
}));

$$("#engines button").forEach((b) => b.addEventListener("click", () => { pick(b.parentElement, b); send({ type: "setEngine", engine: b.dataset.engine }); }));

/* Theme swatches. */
const sw = $("#swatches");
THEMES.forEach((t, k) => {
  const b = document.createElement("button");
  b.className = "sw"; b.dataset.theme = t[0]; b.setAttribute("aria-label", t[1]); b.setAttribute("aria-pressed", String(k === 0));
  b.style.background = `linear-gradient(135deg,${t[2]},${t[4]})`;
  b.addEventListener("click", (ev) => {
    if (!reduce && ev.clientX) {
      const r = document.createElement("div"); r.className = "ripple";
      r.style.left = ev.clientX + "px"; r.style.top = ev.clientY + "px";
      r.style.background = `radial-gradient(circle,${t[5]}66,${t[4]}44 45%,transparent 70%)`;
      document.body.appendChild(r);
      r.animate([{ transform: "scale(0)", opacity: 0.95 }, { transform: "scale(170)", opacity: 0 }], { duration: 1700, easing: "cubic-bezier(.16,1,.3,1)" }).onfinish = () => r.remove();
    }
    applyTheme(t); pick(sw, b); Music.bell([69, 72, 74, 77, 79, 81][k], 0.032); kick(0.25);
    send({ type: "setTheme", theme: t[0] });
  });
  sw.appendChild(b);
});

/* ================= import ================= */
const LOGOS = ["nook", "chrome", "safari", "vivaldi", "ardia"];
const STATE_TEXT = { ready: "Ready", needsFullDiskAccess: "Needs Full Disk Access", notFound: "Not found", failed: "Couldn't read this one" };
const imported = new Set();
let detected = false;
function enterImport() { if (!detected && !importing) send({ type: "detectBrowsers" }); }
function ticked() { return $$("#browsers input:checked").map((i) => i.value); }
/* A browser with several profiles needs at least one of them chosen. */
function profilesMissing() {
  return ticked().some((id) => { const f = $(`#profilePanel fieldset[data-source="${id}"]`); return f && !f.querySelector("input:checked"); });
}
function syncProfiles() { $$("#profilePanel fieldset").forEach((f) => { const c = $(`.bcard[data-id="${f.dataset.source}"] input`); f.disabled = importing || !(c && c.checked); }); }
function syncImportButton() { syncProfiles(); if (!importing && $("#importBtn").textContent !== "All in") $("#importBtn").disabled = ticked().length === 0 || profilesMissing(); }
function renderProfiles(browsers) {
  const panel = $("#profilePanel"); panel.innerHTML = "";
  browsers.filter((b) => (b.profiles || []).length > 1).forEach((b) => {
    const f = document.createElement("fieldset"); f.dataset.source = b.id;
    const lg = document.createElement("legend"); lg.textContent = `${b.name} profiles`; f.appendChild(lg);
    const last = Math.max(0, b.profiles.findIndex((p) => p.lastUsed));
    b.profiles.forEach((p, i) => {
      const l = document.createElement("label"); const box = document.createElement("input");
      box.type = "checkbox"; box.value = p.id; box.checked = i === last;
      box.setAttribute("aria-label", `Import ${b.name} profile ${p.name}`);
      box.addEventListener("change", syncImportButton);
      l.appendChild(box); l.append(p.name); f.appendChild(l);
    });
    panel.appendChild(f);
  });
}
function profilePicks(ids) {
  const out = [];
  ids.forEach((id) => $$(`#profilePanel fieldset[data-source="${id}"] input:checked`).forEach((i) => out.push({ source: id, profile: i.value })));
  return out;
}
function card(b, k) {
  const el = document.createElement("label");
  el.className = "bcard" + (b.isDefault ? " def" : ""); el.dataset.id = b.id;
  el.style.animationDelay = (0.25 + k * 0.12).toFixed(2) + "s";
  const box = document.createElement("input");
  box.type = "checkbox"; box.value = b.id; box.checked = !b.alreadyImported && b.state !== "notFound";
  box.setAttribute("aria-label", `Import from ${b.name}`);
  box.addEventListener("change", syncImportButton);
  el.appendChild(box);
  if (LOGOS.includes(b.id)) {
    const img = document.createElement("img"); img.className = "logo"; img.src = `browsers/${b.id}.png`; img.alt = "";
    el.appendChild(img);
  } else {
    const l = document.createElement("span"); l.className = "letter"; l.setAttribute("aria-hidden", "true"); l.textContent = b.name.slice(0, 1);
    el.appendChild(l);
  }
  const name = document.createElement("span"); name.textContent = b.name; el.appendChild(name);
  const small = document.createElement("small"); small.className = "info"; el.appendChild(small);
  if (b.isDefault) { const tag = document.createElement("span"); tag.className = "tag"; tag.textContent = "Your default browser"; el.appendChild(tag); }
  setCardState(el, b.alreadyImported ? "imported" : b.state);
  return el;
}
function extCard(e, k) {
  const el = document.createElement("label");
  el.className = "bcard"; el.dataset.id = e.id;
  el.style.animationDelay = (0.25 + k * 0.12).toFixed(2) + "s";
  const box = document.createElement("input");
  box.type = "checkbox"; box.value = e.id; box.checked = true;
  box.setAttribute("aria-label", `Add ${e.name}`);
  box.addEventListener("change", syncExt);
  el.appendChild(box);
  const l = document.createElement("span"); l.className = "letter"; l.setAttribute("aria-hidden", "true"); l.textContent = e.name.slice(0, 1); el.appendChild(l);
  const name = document.createElement("span"); name.textContent = e.name; el.appendChild(name);
  const small = document.createElement("small"); small.textContent = `From ${e.from}`; el.appendChild(small);
  return el;
}
function syncExt() { $("#extBtn").disabled = !$$("#extList input:checked").length; }
$("#extBtn").addEventListener("click", () => {
  const ids = [...$$("#extList input:checked")].map((i) => i.value);
  $("#extBtn").disabled = true; $("#extNote").textContent = "Waiting for your OK…";
  send({ type: "installExtensions", ids });
});
function setCardState(el, state) {
  el.dataset.state = state;
  const small = el.querySelector(".info");
  small.textContent = state === "imported" ? "Imported" : STATE_TEXT[state] || "";
  const old = el.querySelector(".access"); if (old) old.remove();
  if (state === "needsFullDiskAccess") {
    const b = document.createElement("button"); b.className = "access"; b.textContent = "Show me how";
    b.addEventListener("click", (e) => { e.preventDefault(); send({ type: "startImport", sources: [el.dataset.id] }); });
    el.appendChild(b);
  }
}
const total = { spaces: 0, tabs: 0, bookmarks: 0, history: 0 };
const shown = { spaces: 0, tabs: 0, bookmarks: 0, history: 0 };
const LABELS = { spaces: "spaces", tabs: "tabs", bookmarks: "bookmarks", history: "history items" };
let rolling = 0;
function rollCounts() {
  if (rolling) return;
  const c = $("#counts"); let lastTick = 0;
  const tick = (t) => {
    let moving = false;
    for (const k in total) {
      const d = total[k] - shown[k];
      if (Math.abs(d) >= 1 && !reduce) { shown[k] += Math.ceil(Math.abs(d) * 0.08) * Math.sign(d); moving = true; } else shown[k] = total[k];
    }
    c.innerHTML = "";
    for (const k in total) {
      const s = document.createElement("span"); const b = document.createElement("b");
      b.textContent = shown[k].toLocaleString(); s.appendChild(b); s.append(LABELS[k]); c.appendChild(s);
    }
    if (moving && t - lastTick > 90) { Music.tick(); lastTick = t; }
    rolling = moving ? requestAnimationFrame(tick) : 0;
  };
  rolling = requestAnimationFrame(tick);
}
$("#importBtn").addEventListener("click", () => {
  const list = ticked();
  if (!list.length || importing) return;
  importing = true; updateNext();
  const b = $("#importBtn"); b.disabled = true; b.textContent = "Importing…";
  $$("#browsers input").forEach((i) => (i.disabled = true));
  const picks = profilePicks(list);
  send(picks.length ? { type: "startImport", sources: list, profiles: picks } : { type: "startImport", sources: list });
  syncProfiles();
});
$("#skipImport").addEventListener("click", () => { if (!importing) show(step(cur, 1)); });
function setMeter(f) {
  $("#meterBar").style.width = Math.round(f * 100) + "%";
  $(".meter").setAttribute("aria-valuenow", String(Math.round(f * 100)));
}
function flyAway() {
  if (reduce) return;
  const cards = $$(".bcard").filter((c) => imported.has(c.dataset.id));
  cards.forEach((c, k) => {
    const r = c.getBoundingClientRect();
    c.classList.add("gone"); c.style.animation = "none"; c.style.opacity = 1; c.style.transform = "none";
    requestAnimationFrame(() => {
      c.style.transition = `transform 1s cubic-bezier(.7,0,.3,1) ${k * 0.07}s,opacity .6s ease ${0.45 + k * 0.07}s`;
      c.style.transform = `translate(${innerWidth / 2 - (r.left + r.width / 2)}px,${innerHeight * 0.28 - (r.top + r.height / 2)}px) scale(.08) rotate(${(k - 1.5) * 25}deg)`;
      c.style.opacity = 0;
    });
  });
  setTimeout(() => { kick(0.9); Music.bell(74, 0.03); }, 1100);
}

/* ================= lessons ================= */
let ds = 0;
const dp = $("#dpager");
function sp(i) { ds = (i + 3) % 3; dp.style.transform = `translateX(${-ds * 165}px)`; Music.bell([74, 72, 69][ds], 0.03); if (ds !== 0) done("tSpace", true); }
let wheelLock = 0;
addEventListener("wheel", (e) => {
  if (ORDER[cur] !== "spaces" || Math.abs(e.deltaX) < 25 || performance.now() < wheelLock) return;
  wheelLock = performance.now() + 500; sp(ds + (e.deltaX > 0 ? 1 : -1));
}, { passive: true });
addEventListener("keydown", (e) => {
  if (ORDER[cur] === "spaces" && e.altKey && /^Digit[1-3]$/.test(e.code)) { e.preventDefault(); sp(+e.code.slice(5) - 1); }
  if (ORDER[cur] === "search" && e.metaKey && e.key === "t") { e.preventDefault(); openBar(true); }
});
const activate = (el, f) => { el.addEventListener("click", f); el.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); f(); } }); };
activate($("#demoSpaces"), () => sp(ds + 1));
function openBar(tell) { $("#sbar").classList.add("on"); done("tSearch", tell); }
activate($("#demoSearch"), () => openBar(true));
const tabs = $$("#sleepTabs div"), hov = $("#hov");
tabs.forEach((tb) => {
  tb.addEventListener("mouseenter", () => {
    hov.style.top = tb.offsetTop + tb.offsetHeight + 14 + "px";
    $("#hovT").textContent = tb.textContent; $("#hovH").textContent = tb.dataset.host;
    $("#hovM").textContent = tb.classList.contains("zz") ? "Asleep · 0 MB" : "Current RAM: " + tb.dataset.mb + " MB";
    hov.classList.add("on");
  });
  tb.addEventListener("mouseleave", () => hov.classList.remove("on"));
});
$("#ffwd").addEventListener("click", () => {
  let m = 1510;
  const sleepers = tabs.slice(1).filter((t) => t.textContent !== "Videos");
  sleepers.forEach((t, k) => setTimeout(() => {
    t.classList.add("zz"); m -= +t.dataset.mb;
    $("#mem").textContent = "Memory " + (m / 1000).toFixed(1) + " GB";
    $("#memBar").style.width = (m / 1510) * 92 + "%";
    Music.bell(81 - k * 2, 0.025);
    if (k === sleepers.length - 1) done("tSleep", true);
  }, reduce ? 0 : 350 + k * 420));
});
$("#plink").addEventListener("click", (e) => { e.preventDefault(); $("#peek").classList.add("on"); Music.bell(77, 0.03); });
$("#toSplit").addEventListener("click", () => {
  $("#peek").classList.remove("on");
  const b = $("#pB"); b.style.flex = "1"; b.style.padding = "14px";
  b.innerHTML = '<b style="font-family:var(--serif);font-weight:500">Moment of inertia table</b>';
  done("tPeek", true);
});
$("#toTab").addEventListener("click", () => { $("#peek").classList.remove("on"); done("tPeek", true); });
$("#bitwarden").addEventListener("click", () => send({ type: "installBitwarden" }));

/* ================= from the app ================= */
const LESSON_IDS = { spaces: "tSpace", search: "tSearch", sleep: "tSleep", peek: "tPeek" };
function restore(s) {
  setReduce(!!s.reduceMotion);
  replay = !!s.replay;
  caps.bitwarden = !!s.bitwarden;
  (s.imported || []).forEach((id) => imported.add(id));
  const press = (sel, attr, v) => { if (v) $$(sel).forEach((b) => b.setAttribute("aria-pressed", String(b.dataset[attr] === v))); };
  press(".preset", "preset", s.preset);
  press("#appearance button", "appearance", s.appearance);
  press("#fonts button", "font", s.font);
  press("#engines button", "engine", s.engine);
  if (s.font) document.body.style.fontFamily = FONTS[s.font];
  const t = THEMES.find((x) => x[0] === s.theme);
  if (t) { applyTheme(t); press("#swatches button", "theme", s.theme); }
  (s.lessons || []).forEach((l) => { const id = LESSON_IDS[l]; if (id) $("#" + id).classList.add("done"); });
  const i = ORDER.indexOf(s.scene);
  if (i > 0) { begun = true; Music.start(); show(visits(i) ? i : step(i, 1), 1, false); }
}
window.onyxNative = {
  receive(m) {
    switch (m && m.type) {
      case "state": restore(m); break;
      case "browsers": {
        detected = true;
        const box = $("#browsers"); box.innerHTML = "";
        m.browsers.forEach((b, k) => box.appendChild(card(b, k)));
        renderProfiles(m.browsers);
        if (!m.browsers.length) {
          $("#importBtn").textContent = "Nothing to import";
          // A Mac with no other browser: the scene must not say it found some.
          $("#scene-import .lede").textContent = "There's no other browser on this Mac to bring over. You can import later from the File menu.";
        }
        syncImportButton();
        break;
      }
      case "extensions": {
        caps.extensions = true;
        const box = $("#extList"); box.innerHTML = "";
        m.items.forEach((e, k) => box.appendChild(extCard(e, k)));
        syncExt(); updateNext();
        break;
      }
      case "extensionsDone": {
        const n = m.installed.length;
        $("#extNote").textContent = n ? `${n} added.${m.failed ? ` ${m.failed} weren't.` : ""}` : "Nothing was added.";
        $$("#extList .bcard").forEach((c) => { if (m.installed.includes(c.dataset.id)) { c.querySelector("input").checked = false; c.querySelector("input").disabled = true; c.querySelector("small").textContent = "Added"; } });
        syncExt();
        break;
      }
      case "importProgress": {
        const el = $(`.bcard[data-id="${m.source}"]`);
        if (el) setCardState(el, m.state);
        if (m.state === "ready") { for (const k in total) total[k] += m.counts[k]; rollCounts(); }
        setMeter(m.total ? m.done / m.total : 1);
        break;
      }
      case "importDone": {
        importing = false;
        for (const k in total) total[k] = m.counts[k];
        rollCounts(); setMeter(1);
        const ul = $("#importLines"); ul.textContent = "";
        (m.lines || []).forEach((t) => { const li = document.createElement("li"); li.textContent = t; ul.appendChild(li); });
        $$(".bcard").forEach((c) => {
          const id = c.dataset.id, box = c.querySelector("input");
          if (box.checked && !(m.needsAccess || []).includes(id) && c.dataset.state === "ready") { imported.add(id); setCardState(c, "imported"); box.checked = false; }
          box.disabled = false;
        });
        syncProfiles();
        const b = $("#importBtn");
        if ((m.needsAccess || []).length) { b.textContent = "Import everything"; syncImportButton(); }
        else { b.textContent = "All in"; b.disabled = true; }
        Music.chime(); kick(0.5); setTimeout(flyAway, 700); updateNext();
        break;
      }
      case "lessonDone": { const id = LESSON_IDS[m.lesson]; if (id) { if (m.lesson === "spaces") sp(1); if (m.lesson === "search") $("#sbar").classList.add("on"); done(id, false); } break; }
      case "capability": if (m.name === "bitwarden") caps.bitwarden = !!m.available; updateNext(); break;
      case "unavailable": if (m.what === "bitwarden") $("#extrasNote").textContent = "Extensions arrive in a later update."; break;
      case "defaultBrowser":
        $("#defaultNote").textContent = m.reply === "asked" ? "macOS will ask you to confirm." : m.reply === "notEligible" ? "This works once Onyx can open web links." : "That didn't work. Try again from System Settings.";
        break;
    }
  },
};
/* A resumed tour starts its music on the first touch (WebKit needs a gesture). */
addEventListener("pointerdown", () => { if (Music.ctx && Music.ctx.state === "suspended" && Music.on) Music.ctx.resume(); });
send({ type: "ready" });
