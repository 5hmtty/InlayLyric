const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;

const $ = (id) => document.getElementById(id);
const pill = $("pill");
const coverEl = $("cover");
const coverImg = $("coverImg");
const coverFallback = $("coverFallback");
const textEl = $("text");
const mainRow = $("mainRow");
const mainEl = $("main");

let settings = null;
let active = null;
let renderedSig = "";
let coverSrc = "";
let recognizing = false;
let clicking = false;
let toggling = false;

const scrollState = {
  idx: -1,
  lineStart: 0,
  lineEnd: 0,
  mainOverflow: 0,
  mainNatural: 0,
  mainBox: 0,
  plan: null,
};

const HOLD_START_MS = 450;
const HOLD_END_MS = 350;
const SCROLL_SPEED_PX_PER_S = 36;
const OPTICAL_SAMPLE = "中あ";
let opticalFontKey = "";
let opticalShiftPx = 0;
let opticalMetricCtx = null;

function nowPos() {
  if (!active) return 0;
  const offset = settings ? Number(settings.offset_ms) || 0 : 0;
  const elapsed = active.playing === false ? 0 : Date.now() - active.anchor_wall_ms;
  return active.anchor_offset_ms + offset + elapsed;
}

function lineAt(pos) {
  if (!active || !active.lines || !active.lines.length) return -1;
  let lo = 0;
  let hi = active.lines.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (active.lines[mid].time_ms <= pos) lo = mid + 1;
    else hi = mid;
  }
  return lo - 1;
}

function currentInfo() {
  if (!active) {
    return { placeholder: true, main: "点击识别歌曲", idx: -1 };
  }
  const lines = active.lines || [];
  const idx = lineAt(nowPos());
  const track = active.artist ? `${active.title || "InlayLyric"} - ${active.artist}` : active.title || "InlayLyric";
  if (!lines.length || idx < 0) {
    return { placeholder: false, main: track, idx: -1 };
  }
  const line = lines[idx];
  return { placeholder: false, main: line.text || track, idx };
}

function layoutHeight() {
  const pillHeight = pill.getBoundingClientRect().height || pill.clientHeight;
  if (pillHeight > 0) return pillHeight;
  const viewport = window.innerHeight || document.documentElement.clientHeight;
  if (viewport > 0) return viewport;
  const fallback = Number(settings && settings.taskbar_height);
  return Number.isFinite(fallback) && fallback > 0 ? fallback : 32;
}

function currentFontPx() {
  const height = layoutHeight();
  const pct = Number(settings && settings.taskbar_font_pct) || 38;
  const maxFont = Math.min(22, Math.max(11, height - 8));
  return Math.max(11, Math.min(maxFont, Math.round((height * pct) / 100)));
}

const GLASS_TEXT_PRESETS = {
  orig: { text: "#F7FAFF", placeholder: "rgba(224, 234, 246, .82)", icon: "rgba(224, 234, 246, .8)" },
  pearl: { text: "#EEF2F7", placeholder: "#C8CFD8", icon: "rgba(236, 241, 248, .78)" },
  pure: { text: "#FFFFFF", placeholder: "#D2D9E2", icon: "rgba(255, 255, 255, .82)" },
  silver: { text: "#D9DFE8", placeholder: "#B8C0CB", icon: "rgba(217, 223, 232, .78)" },
};
const CERAMIC_TEXT_PRESETS = {
  orig: { text: "", placeholder: "", icon: "" },
  graphite: { text: "#36393E", placeholder: "#575B62", icon: "#6B6F76" },
  ink: { text: "#23262B", placeholder: "#4E525A", icon: "#5D6168" },
  soft: { text: "#5B6068", placeholder: "#73777F", icon: "#82868D" },
};

function hexToRgb(hex) {
  const m = /^#([0-9a-f]{6})$/i.exec(String(hex || ""));
  if (!m) return null;
  const n = parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function rgbaOf(rgb, alpha) {
  return `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${alpha})`;
}

function resolveGlassText(s) {
  const key = (s && s.taskbar_glass_text) || "orig";
  if (key === "custom") {
    const rgb = hexToRgb(s && s.taskbar_glass_text_custom);
    if (rgb) {
      return { text: rgbaOf(rgb, 1), placeholder: rgbaOf(rgb, 0.75), icon: rgbaOf(rgb, 0.7) };
    }
  }
  return GLASS_TEXT_PRESETS[key] || GLASS_TEXT_PRESETS.orig;
}

function resolveCeramicText(s) {
  const key = (s && s.taskbar_ceramic_text) || "orig";
  if (key === "custom") {
    const rgb = hexToRgb(s && s.taskbar_ceramic_text_custom);
    if (rgb) {
      return { text: rgbaOf(rgb, 1), placeholder: rgbaOf(rgb, 0.62), icon: rgbaOf(rgb, 0.6) };
    }
  }
  return CERAMIC_TEXT_PRESETS[key] || CERAMIC_TEXT_PRESETS.orig;
}

function applyAppearance(info) {
  const style = (settings && settings.taskbar_style) || "glass";
  const height = layoutHeight();
  const font = currentFontPx();
  const opacity = Number(settings && settings.taskbar_opacity);
  const bgOpacity = Number.isFinite(opacity) ? Math.min(1, Math.max(0.4, opacity)) : 1;
  const family = ((settings && settings.taskbar_font_family) || "").trim();
  const fallback = '"Microsoft YaHei UI", "Segoe UI", system-ui, sans-serif';
  document.documentElement.style.setProperty(
    "--family",
    family ? `"${family.replace(/"/g, "")}", ${fallback}` : fallback
  );
  let weight = 500;
  if (/WenKai/i.test(family)) weight = 400;
  document.documentElement.style.setProperty("--main-weight", String(weight));
  document.documentElement.style.setProperty("--font-size", `${font}px`);
  document.documentElement.style.setProperty("--cover-size", `${Math.max(10, Math.round(height * 0.5))}px`);
  document.documentElement.style.setProperty("--cover-radius", `${Math.round(height * 0.175)}px`);
  document.documentElement.style.setProperty("--pill-gap", `${Math.round(height * 0.2)}px`);
  document.documentElement.style.setProperty("--pill-pad-left", `${Math.round(height * 0.275)}px`);
  document.documentElement.style.setProperty("--pill-pad-right", `${Math.round(height * 0.375)}px`);
  document.documentElement.style.setProperty("--bg-opacity", String(bgOpacity));
  const glassText = resolveGlassText(settings);
  document.documentElement.style.setProperty("--glass-text", glassText.text);
  document.documentElement.style.setProperty("--glass-placeholder", glassText.placeholder);
  document.documentElement.style.setProperty("--glass-icon", glassText.icon);
  const ceramicText = resolveCeramicText(settings);
  if (ceramicText.text) {
    document.documentElement.style.setProperty("--ceramic-text", ceramicText.text);
    document.documentElement.style.setProperty("--ceramic-placeholder", ceramicText.placeholder);
  } else {
    document.documentElement.style.removeProperty("--ceramic-text");
    document.documentElement.style.removeProperty("--ceramic-placeholder");
  }
  if (ceramicText.icon) {
    document.documentElement.style.setProperty("--ceramic-icon", ceramicText.icon);
  } else {
    document.documentElement.style.removeProperty("--ceramic-icon");
  }
  document.body.dataset.glassBase = (settings && settings.taskbar_glass_base) || "orig";
  document.body.dataset.glassRec = (settings && settings.taskbar_glass_rec) || "rich";
  document.body.dataset.ceramicBase = (settings && settings.taskbar_ceramic_base) || "orig";
  document.body.dataset.ceramicRec = (settings && settings.taskbar_ceramic_rec) || "text";
  document.body.classList.toggle("glass", style !== "ceramic");
  document.body.classList.toggle("ceramic", style === "ceramic");
  document.body.classList.toggle("placeholder", !!info.placeholder);
  document.body.classList.toggle("no-cover", settings ? settings.taskbar_show_icon === false : false);
  syncGlassFx();
}

function updateOpticalShift() {
  const cs = getComputedStyle(mainEl);
  const key = `${cs.fontFamily}|${cs.fontWeight}|${cs.fontSize}|${cs.lineHeight}`;
  if (key === opticalFontKey) return;
  opticalFontKey = key;
  opticalShiftPx = 0;
  const emPx = parseFloat(cs.fontSize) || 0;
  if (emPx > 0) {
    const probe = document.createElement("span");
    probe.style.cssText = "display:inline-block;width:0;height:0;margin:0;padding:0;border:0;vertical-align:baseline;";
    mainEl.appendChild(probe);
    const baselineY = probe.getBoundingClientRect().top;
    probe.remove();
    const lineRect = mainEl.getBoundingClientRect();
    opticalMetricCtx ||= document.createElement("canvas").getContext("2d");
    if (opticalMetricCtx) {
      opticalMetricCtx.font = `${cs.fontWeight} 1000px ${cs.fontFamily}`;
      const metrics = opticalMetricCtx.measureText(OPTICAL_SAMPLE);
      const inkMid = ((metrics.actualBoundingBoxAscent - metrics.actualBoundingBoxDescent) / 2000) * emPx;
      const shift = lineRect.top + lineRect.height / 2 - (baselineY - inkMid);
      if (Number.isFinite(shift)) {
        opticalShiftPx = Math.max(-emPx * 0.08, Math.min(emPx * 0.08, shift));
      }
    }
  }
  document.documentElement.style.setProperty("--text-optical-shift", `${opticalShiftPx.toFixed(3)}px`);
}

function coverTint(rgb) {
  if (!Array.isArray(rgb) || rgb.length < 3) return "";
  const dark = rgb.map((v) => Math.max(0, Math.round(Number(v) * 0.62)));
  return `linear-gradient(135deg, rgb(${rgb[0]}, ${rgb[1]}, ${rgb[2]}), rgb(${dark[0]}, ${dark[1]}, ${dark[2]}))`;
}

function updateCover(placeholder) {
  const url = !placeholder && active ? active.cover_url : "";
  if (!url) {
    coverImg.classList.add("hidden");
    coverImg.removeAttribute("src");
    coverSrc = "";
    coverEl.classList.add("no-img");
    coverEl.classList.remove("has-img");
    coverEl.style.background = placeholder ? "" : coverTint(active && active.cover_color);
    coverFallback.textContent = "♪";
    return;
  }
  coverEl.classList.remove("no-img");
  coverEl.classList.add("has-img");
  coverEl.style.background = "";
  coverImg.classList.remove("hidden");
  if (coverSrc !== url) {
    coverSrc = url;
    coverImg.src = url;
  }
}

function measureLayout() {
  const wantCenter = settings ? settings.taskbar_text_center !== false : false;
  // 居中模式会额外留出右侧内边距，先在居中状态下测量；
  // 若居中放不下则切回普通布局再按实际可用宽度重新测量，避免用居中窄宽度误判溢出。
  document.body.classList.add("center-text");
  const centeredBox = mainRow.clientWidth;
  const naturalWidth = mainEl.scrollWidth;
  if (wantCenter && naturalWidth <= centeredBox) {
    scrollState.mainBox = centeredBox;
    scrollState.mainNatural = naturalWidth;
    scrollState.mainOverflow = 0;
    return;
  }
  document.body.classList.remove("center-text");
  scrollState.mainBox = mainRow.clientWidth;
  scrollState.mainNatural = mainEl.scrollWidth;
  scrollState.mainOverflow = Math.max(0, scrollState.mainNatural - scrollState.mainBox);
}

function updatePlan() {
  const line =
    active && scrollState.idx >= 0 && active.lines && active.lines[scrollState.idx]
      ? active.lines[scrollState.idx]
      : null;
  scrollState.plan = line
    ? buildPlan(line, { start: scrollState.lineStart, end: scrollState.lineEnd }, scrollState.mainOverflow)
    : null;
}

function lineTiming(line, idx) {
  const start = Number(line.time_ms) || 0;
  let end = 0;
  if (active && active.lines && active.lines[idx + 1]) {
    end = Number(active.lines[idx + 1].time_ms) || 0;
  }
  if (!end || end <= start) {
    const duration = active && Number(active.duration_ms) ? Number(active.duration_ms) : 0;
    end = duration > start ? duration : start + 8000;
  }
  return { start, end };
}

function preciseOffset(line, pos, naturalWidth, boxWidth, overflow) {
  const words = line.words;
  if (!Array.isArray(words) || !words.length) return null;
  const total = Math.max(1, [...(line.text || "")].length);
  let chars = 0;
  let activeRatio = 0;
  for (const word of words) {
    const text = String(word.text ?? word.word ?? "");
    const len = Math.max(1, [...text].length);
    const start = Number(word.start_ms ?? word.start ?? word.time_ms ?? 0);
    const end = Number(word.end_ms ?? word.end ?? start + (Number(word.duration_ms) || 0));
    if (pos >= start) {
      const progress = end > start ? Math.min(1, Math.max(0, (pos - start) / (end - start))) : 1;
      activeRatio = (chars + len * progress) / total;
    }
    if (pos < end || end <= start) break;
    chars += len;
    activeRatio = Math.min(1, chars / total);
  }
  return Math.min(overflow, Math.max(0, activeRatio * naturalWidth - boxWidth * 0.5));
}

function wordTimes(line) {
  if (!Array.isArray(line.words) || !line.words.length) return null;
  let first = Infinity;
  let last = -Infinity;
  for (const word of line.words) {
    const start = Number(word.start_ms ?? word.start ?? word.time_ms ?? 0);
    const end = Number(word.end_ms ?? word.end ?? start + (Number(word.duration_ms) || 0));
    if (Number.isFinite(start)) first = Math.min(first, start);
    if (Number.isFinite(end)) last = Math.max(last, end);
  }
  if (!Number.isFinite(first) || !Number.isFinite(last) || last <= first) return null;
  return { first, last };
}

function buildPlan(line, timing, overflow) {
  const span = Math.max(1, timing.end - timing.start);
  let holdStart = Math.min(HOLD_START_MS, span * 0.2);
  let holdEnd = Math.min(HOLD_END_MS, span * 0.18);
  let startAt = timing.start + holdStart;
  let endLimit = timing.end - holdEnd;
  if (endLimit <= startAt) {
    startAt = timing.start;
    endLimit = Math.max(timing.end, startAt + 1);
  }
  const words = wordTimes(line);
  if (words) {
    startAt = Math.max(startAt, Math.min(words.first, endLimit));
    endLimit = Math.min(endLimit, Math.max(words.last, startAt + 1));
    if (endLimit <= startAt) {
      startAt = timing.start;
      endLimit = Math.max(timing.end, startAt + 1);
    }
    return { startAt, endAt: endLimit, precise: true };
  }
  const available = Math.max(0, endLimit - startAt);
  const desired = overflow > 0 ? (overflow / SCROLL_SPEED_PX_PER_S) * 1000 : 0;
  const duration = Math.min(available, desired);
  return { startAt, endAt: startAt + duration, precise: false };
}

function resetTransforms() {
  mainEl.style.transform = "translateX(0)";
}

function tick() {
  if (active && scrollState.idx >= 0 && active.lines && active.lines[scrollState.idx]) {
    const line = active.lines[scrollState.idx];
    const pos = nowPos();
    const overflow = scrollState.mainOverflow;
    let offset = 0;
    if (overflow > 0 && scrollState.plan) {
      const plan = scrollState.plan;
      if (pos <= plan.startAt) {
        offset = 0;
      } else if (pos >= plan.endAt) {
        offset = overflow;
      } else if (plan.precise) {
        const precise = preciseOffset(line, pos, scrollState.mainNatural, scrollState.mainBox, overflow);
        offset = precise === null ? overflow : precise;
      } else {
        const span = Math.max(1, plan.endAt - plan.startAt);
        offset = overflow * Math.min(1, Math.max(0, (pos - plan.startAt) / span));
      }
    }
    mainEl.style.transform = `translateX(${(-offset).toFixed(2)}px)`;
  } else {
    resetTransforms();
  }
  requestAnimationFrame(tick);
}

function createLeaveLayer(prevText) {
  mainRow.querySelectorAll(".line-leave").forEach((el) => el.remove());
  const rowRect = mainRow.getBoundingClientRect();
  const prevRect = mainEl.getBoundingClientRect();
  const leave = document.createElement("span");
  leave.className = "main line-leave";
  leave.textContent = prevText;
  leave.style.cssText = `position:absolute;left:${prevRect.left - rowRect.left}px;top:${prevRect.top - rowRect.top}px;transform:none;width:max-content;pointer-events:none;`;
  mainRow.appendChild(leave);
  return leave;
}

function playLineMotion(leave, motion) {
  const ease = "cubic-bezier(.22, 1, .36, 1)";
  let out = [{ opacity: 1 }, { opacity: 0 }];
  let enter = [{ opacity: 0 }, { opacity: 1 }];
  let dur = 180;
  if (motion === "slide") {
    dur = 200;
    out = [
      { opacity: 1, transform: "translateX(0)" },
      { opacity: 0, transform: "translateX(-14px)" },
    ];
    enter = [
      { opacity: 0, transform: "translateX(14px)" },
      { opacity: 1, transform: "translateX(0)" },
    ];
  } else if (motion === "rise") {
    dur = 220;
    out = [
      { opacity: 1, transform: "translateY(0)" },
      { opacity: 0, transform: "translateY(-8px)" },
    ];
    enter = [
      { opacity: 0, transform: "translateY(8px)" },
      { opacity: 1, transform: "translateY(0)" },
    ];
  }
  if (leave && leave.animate) {
    const anim = leave.animate(out, {
      duration: dur,
      easing: motion === "fade" ? "ease-in" : ease,
      fill: "both",
    });
    anim.finished.catch(() => {}).finally(() => leave.remove());
    setTimeout(() => leave.remove(), dur + 80);
  }
  if (mainEl.animate) {
    mainEl.animate(enter, { duration: dur, easing: ease, fill: "backwards" });
  }
}

function render(force) {
  const info = currentInfo();
  const style = (settings && settings.taskbar_style) || "glass";
  applyAppearance(info);
  pill.setAttribute("aria-label", active && active.source === "media" ? "任务栏歌词（点击播放或暂停）" : "任务栏歌词（点击识别当前歌曲）");

  const sig = [
    style,
    info.placeholder,
    info.idx,
    info.main,
    active ? (active.cover_url || "").slice(-48) : "",
    active ? active.cover_color : "",
    active ? active.source : "",
    settings ? settings.taskbar_show_icon : "",
    settings ? settings.taskbar_text_center : "",
    currentFontPx(),
    layoutHeight(),
    settings ? settings.taskbar_font_family : "",
    settings ? settings.taskbar_motion : "",
  ].join("\u0001");
  if (!force && sig === renderedSig) return;
  const hadRendered = renderedSig !== "";
  const prevText = mainEl.textContent;
  const motion = settings ? settings.taskbar_motion || "slide" : "slide";
  const reduced = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const animateSwap = hadRendered && prevText && prevText !== info.main && motion !== "none" && !reduced;
  const leave = animateSwap ? createLeaveLayer(prevText) : null;
  renderedSig = sig;

  updateCover(!!info.placeholder);
  mainEl.textContent = info.main;
  updateOpticalShift();
  resetTransforms();
  if (animateSwap) playLineMotion(leave, motion);

  scrollState.idx = info.idx;
  if (info.idx >= 0 && active && active.lines && active.lines[info.idx]) {
    const timing = lineTiming(active.lines[info.idx], info.idx);
    scrollState.lineStart = timing.start;
    scrollState.lineEnd = timing.end;
  } else {
    scrollState.lineStart = 0;
    scrollState.lineEnd = 1;
  }
  measureLayout();
  updatePlan();
}

function remeasureAfterFonts() {
  measureLayout();
  updatePlan();
  resetTransforms();
  if (!document.fonts) return;
  const font = currentFontPx();
  const family = ((settings && settings.taskbar_font_family) || "").trim();
  const load = family
    ? document.fonts.load(`500 ${font}px "${family.replace(/"/g, "")}"`).catch(() => {})
    : Promise.resolve();
  Promise.resolve(load)
    .then(() => document.fonts.ready)
    .then(() => {
      opticalFontKey = "";
      updateOpticalShift();
      measureLayout();
      updatePlan();
      resetTransforms();
    });
}

function applyState(st) {
  if (!st) return;
  settings = st.settings || settings;
  active = st.active || null;
  renderedSig = "";
  render(true);
  remeasureAfterFonts();
}

coverImg.addEventListener("error", () => {
  coverImg.classList.add("hidden");
  coverEl.classList.add("no-img");
  coverEl.classList.remove("has-img");
  coverFallback.textContent = "♪";
});

function setRecognizing(on) {
  recognizing = on;
  document.body.classList.toggle("recognizing", on);
  syncGlassFx();
}

function recognizeClick() {
  if (clicking) return;
  clicking = true;
  invoke("recognize_now")
    .catch((err) => {
      console.error("recognize failed", err);
      setRecognizing(false);
    })
    .finally(() => {
      clicking = false;
    });
}

function togglePlaybackClick() {
  if (toggling) return;
  toggling = true;
  invoke("toggle_playback")
    .catch((err) => {
      console.error("toggle playback failed", err);
    })
    .finally(() => {
      toggling = false;
    });
}

function handlePillClick() {
  if (active && active.source === "media") togglePlaybackClick();
  else recognizeClick();
}

pill.addEventListener("click", handlePillClick);

pill.addEventListener("contextmenu", (event) => {
  event.preventDefault();
  invoke("taskbar_menu").catch((err) => console.error("taskbar menu failed", err));
});

listen("desk-state", (event) => applyState(event.payload));
listen("recognize-started", () => setRecognizing(true));
listen("recognize-retry", () => setRecognizing(true));
listen("recognize-state", (event) => {
  if (event.payload === "ok") setRecognizing(false);
  else if (event.payload === "idle") setRecognizing(false);
  else if (event.payload === "fail" && !(settings && settings.auto_recognize)) setRecognizing(false);
});
listen("settings-changed", async () => {
  try {
    applyState(await invoke("get_desk_state"));
    if (settings && !settings.auto_recognize) setRecognizing(false);
  } catch (err) {
    console.error("refresh taskbar state failed", err);
  }
});

window.addEventListener("resize", () => {
  applyAppearance(currentInfo());
  opticalFontKey = "";
  updateOpticalShift();
  measureLayout();
  updatePlan();
});

if (document.fonts) {
  document.fonts.addEventListener("loadingdone", () => {
    opticalFontKey = "";
    updateOpticalShift();
    measureLayout();
    updatePlan();
    resetTransforms();
  });
}

setInterval(() => {
  render(false);
}, 120);

requestAnimationFrame(tick);
const recGlCanvas = $("recGl");
const GL_PRESET_SLEEK = {
  coreSig: 19,
  bevelSig: 26,
  bloomSig: 34,
  washSig: 40,
  depth: 0.58,
  straight: 0.80,
  trail: 1.0,
  gain: 0.52,
};
const GL_VERT = `
attribute vec2 aPos;
varying vec2 vUv;
void main() {
  vUv = vec2(aPos.x * 0.5 + 0.5, 0.5 - aPos.y * 0.5);
  gl_Position = vec4(aPos, 0.0, 1.0);
}`;
const GL_FRAG = `
precision mediump float;
varying vec2 vUv;
uniform vec2 uSize;
uniform float uRadius;
uniform float uPos;
uniform float uCoreSig;
uniform float uBevelSig;
uniform float uBloomSig;
uniform float uWashSig;
uniform float uDepth;
uniform float uStraight;
uniform float uTrailMul;
uniform float uOpacity;

const float PI = 3.14159265;

float gauss(float x, float sig) {
  float t = x / sig;
  return exp(-0.5 * t * t);
}

float asymGauss(float ds, float leadSig, float trailSig) {
  return gauss(ds, ds >= 0.0 ? leadSig : trailSig);
}

float wrapDelta(float s, float c, float perim) {
  float d = s - c;
  if (d > 0.5 * perim) d -= perim;
  if (d < -0.5 * perim) d += perim;
  return d;
}

void main() {
  vec2 p = (vUv - 0.5) * uSize;
  float r = max(2.0, min(uRadius, min(uSize.x, uSize.y) * 0.5 - 1.0));
  float hw = max(0.0, uSize.x * 0.5 - 1.0 - r);
  float perim = 4.0 * hw + 2.0 * PI * r;

  float clampedX = clamp(p.x, -hw, hw);
  vec2 q = vec2(p.x - clampedX, p.y);
  float d = r - length(q);

  if (d < 0.4) {
    gl_FragColor = vec4(0.0);
    return;
  }

  float s = 0.0;
  if (p.x > hw) {
    float ang = atan(q.y, q.x);
    s = 2.0 * hw + (ang + 0.5 * PI) * r;
  } else if (p.x < -hw) {
    float ang = atan(q.y, q.x);
    if (ang < 0.0) ang += 2.0 * PI;
    s = 4.0 * hw + PI * r + (ang - 0.5 * PI) * r;
  } else if (p.y <= 0.0) {
    s = p.x + hw;
  } else {
    s = 2.0 * hw + PI * r + (hw - p.x);
  }

  float tCap = clamp(1.0 - (hw - abs(p.x)) / 32.0, 0.0, 1.0);
  float cap = tCap * tCap * (3.0 - 2.0 * tCap);
  float depthScale = mix(uStraight, 1.0, cap) * uDepth;

  float s1 = fract(uPos) * perim;
  float s2 = fract(uPos + 0.5) * perim;
  float ds1 = wrapDelta(s, s1, perim);
  float ds2 = wrapDelta(s, s2, perim);

  float gCore  = max(asymGauss(ds1, uCoreSig,  uCoreSig  * uTrailMul), asymGauss(ds2, uCoreSig,  uCoreSig  * uTrailMul));
  float gBevel = max(asymGauss(ds1, uBevelSig, uBevelSig * uTrailMul), asymGauss(ds2, uBevelSig, uBevelSig * uTrailMul));
  float gBloom = max(asymGauss(ds1, uBloomSig, uBloomSig * uTrailMul), asymGauss(ds2, uBloomSig, uBloomSig * uTrailMul));
  float gWash  = max(asymGauss(ds1, uWashSig,  uWashSig  * uTrailMul), asymGauss(ds2, uWashSig,  uWashSig  * uTrailMul));

  float edgeAA = clamp((d - 0.4) / 0.55, 0.0, 1.0);
  float dAdj = max(0.0, d - 0.85);

  float iCore  = gCore  * 1.00 * exp(-dAdj / 0.98);
  float iBevel = gBevel * 0.98 * exp(-dAdj / (2.55 * mix(0.88, 1.0, cap)));
  float iBloom = gBloom * 0.68 * exp(-dAdj / (6.10 * depthScale));
  float iWash  = gWash  * 0.27 * exp(-dAdj / (13.0 * depthScale));

  float glow = (1.0 - (1.0 - min(1.0, iCore))
                    * (1.0 - min(1.0, iBevel * 0.88))
                    * (1.0 - min(1.0, iBloom * 0.82))
                    * (1.0 - min(1.0, iWash)))
             * edgeAA * (1.0 + 0.10 * cap);

  float dd = d - 1.22;
  float gRim = max(asymGauss(ds1, uCoreSig * 0.86, uCoreSig * 0.86 * uTrailMul),
                   asymGauss(ds2, uCoreSig * 0.86, uCoreSig * 0.86 * uTrailMul));
  float rim = gRim * exp(-(dd * dd) / 0.28) * clamp((d - 0.45) / 0.35, 0.0, 1.0)
            * (0.94 + 0.08 * cap);

  float a = clamp(1.0 - (1.0 - min(1.0, glow)) * (1.0 - min(1.0, rim)), 0.0, 1.0) * uOpacity;

  vec3 col = mix(vec3(0.973, 0.984, 1.0), vec3(1.0), rim);
  gl_FragColor = vec4(col * a, a);
}`;

const glFx = {
  ctx: null,
  program: null,
  quad: null,
  u: null,
  failed: false,
  raf: 0,
  lastTs: 0,
  linearU: 0,
  opacity: 0,
  active: false,
  width: 0,
  height: 0,
  ro: null,
};

function compileShader(gl, type, source) {
  const sh = gl.createShader(type);
  gl.shaderSource(sh, source);
  gl.compileShader(sh);
  if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
    console.error("glass shader compile failed", gl.getShaderInfoLog(sh));
    gl.deleteShader(sh);
    return null;
  }
  return sh;
}

function markGlFailed() {
  glFx.failed = true;
  document.body.classList.add("no-webgl");
  recGlCanvas.style.display = "none";
  if (glFx.raf) cancelAnimationFrame(glFx.raf);
  glFx.raf = 0;
  glFx.lastTs = 0;
  glFx.opacity = 0;
  glFx.active = false;
}

function initGlassFx() {
  if (glFx.ctx || glFx.failed) return !!glFx.ctx;
  const gl = recGlCanvas.getContext("webgl", {
    alpha: true,
    premultipliedAlpha: true,
    antialias: false,
    depth: false,
    stencil: false,
    powerPreference: "low-power",
  });
  if (!gl) {
    markGlFailed();
    return false;
  }
  const vs = compileShader(gl, gl.VERTEX_SHADER, GL_VERT);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, GL_FRAG);
  if (!vs || !fs) {
    markGlFailed();
    return false;
  }
  const program = gl.createProgram();
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    console.error("glass shader link failed", gl.getProgramInfoLog(program));
    markGlFailed();
    return false;
  }
  gl.useProgram(program);
  const quad = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, quad);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const loc = gl.getAttribLocation(program, "aPos");
  gl.enableVertexAttribArray(loc);
  gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
  gl.disable(gl.BLEND);
  gl.disable(gl.DEPTH_TEST);
  glFx.ctx = gl;
  glFx.program = program;
  glFx.quad = quad;
  glFx.u = {
    uSize: gl.getUniformLocation(program, "uSize"),
    uRadius: gl.getUniformLocation(program, "uRadius"),
    uPos: gl.getUniformLocation(program, "uPos"),
    uCoreSig: gl.getUniformLocation(program, "uCoreSig"),
    uBevelSig: gl.getUniformLocation(program, "uBevelSig"),
    uBloomSig: gl.getUniformLocation(program, "uBloomSig"),
    uWashSig: gl.getUniformLocation(program, "uWashSig"),
    uDepth: gl.getUniformLocation(program, "uDepth"),
    uStraight: gl.getUniformLocation(program, "uStraight"),
    uTrailMul: gl.getUniformLocation(program, "uTrailMul"),
    uOpacity: gl.getUniformLocation(program, "uOpacity"),
  };
  recGlCanvas.addEventListener("webglcontextlost", (event) => {
    event.preventDefault();
    glFx.ctx = null;
    markGlFailed();
  });
  if (typeof ResizeObserver !== "undefined") {
    glFx.ro = new ResizeObserver(() => {
      resizeGlassFx();
      if (glFx.raf) return;
      drawGlass();
    });
    glFx.ro.observe(pill);
  }
  resizeGlassFx();
  return true;
}

function glassGeometry() {
  const w = Math.max(1, glFx.width);
  const h = Math.max(1, glFx.height);
  const r = Math.max(2, Math.min(w, h) * 0.5 - 1.0);
  const hw = Math.max(0, w * 0.5 - 1.0 - r);
  const perim = Math.max(1, 4 * hw + 2 * Math.PI * r);
  const shoulder = Math.max(0, Math.min(0.48, (2 * hw - 8) / perim));
  const sigScale = Math.max(0.72, Math.min(1.32, Math.pow(w / 360, 0.38)));
  return { w, h, r, hw, perim, shoulder, sigScale };
}

function resizeGlassFx() {
  const gl = glFx.ctx;
  if (!gl) return;
  const rect = pill.getBoundingClientRect();
  const w = Math.max(1, rect.width || pill.clientWidth || 1);
  const h = Math.max(1, rect.height || pill.clientHeight || 1);
  const dpr = Math.max(1, Math.min(3, window.devicePixelRatio || 1));
  const pw = Math.max(1, Math.round(w * dpr));
  const ph = Math.max(1, Math.round(h * dpr));
  if (recGlCanvas.width !== pw || recGlCanvas.height !== ph) {
    recGlCanvas.width = pw;
    recGlCanvas.height = ph;
  }
  gl.viewport(0, 0, pw, ph);
  glFx.width = w;
  glFx.height = h;
}

function easedGlassU(linearU, shoulder) {
  const k = 0.62;
  const u = linearU - (k * Math.sin(4 * Math.PI * (linearU - shoulder))) / (4 * Math.PI);
  return ((u % 1) + 1) % 1;
}

function drawGlass() {
  const gl = glFx.ctx;
  if (!gl || !glFx.u) return;
  const preset = GL_PRESET_SLEEK;
  const geo = glassGeometry();
  const u = glFx.u;
  gl.useProgram(glFx.program);
  gl.uniform2f(u.uSize, geo.w, geo.h);
  gl.uniform1f(u.uRadius, geo.r);
  gl.uniform1f(u.uPos, easedGlassU(glFx.linearU, geo.shoulder));
  gl.uniform1f(u.uCoreSig, preset.coreSig * geo.sigScale);
  gl.uniform1f(u.uBevelSig, preset.bevelSig * geo.sigScale);
  gl.uniform1f(u.uBloomSig, preset.bloomSig * geo.sigScale);
  gl.uniform1f(u.uWashSig, preset.washSig * geo.sigScale);
  gl.uniform1f(u.uDepth, preset.depth);
  gl.uniform1f(u.uStraight, preset.straight);
  gl.uniform1f(u.uTrailMul, preset.trail);
  gl.uniform1f(u.uOpacity, glFx.opacity * preset.gain);
  gl.clearColor(0, 0, 0, 0);
  gl.clear(gl.COLOR_BUFFER_BIT);
  gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
}

function glassFrame(ts) {
  if (!glFx.ctx) {
    glFx.raf = 0;
    return;
  }
  if (!glFx.lastTs) glFx.lastTs = ts;
  const dt = Math.min(100, Math.max(0, ts - glFx.lastTs));
  glFx.lastTs = ts;
  const wantOn = glFx.active && !document.hidden;
  const target = wantOn ? 1 : 0;
  if (wantOn) {
    glFx.linearU = (glFx.linearU + dt / 3200) % 1;
  }
  const step = dt / 200;
  if (glFx.opacity < target) glFx.opacity = Math.min(target, glFx.opacity + step);
  else if (glFx.opacity > target) glFx.opacity = Math.max(target, glFx.opacity - step);
  drawGlass();
  if (glFx.opacity <= 0 && !wantOn) {
    glFx.raf = 0;
    glFx.lastTs = 0;
    recGlCanvas.style.display = "none";
    return;
  }
  glFx.raf = requestAnimationFrame(glassFrame);
}

function stopGlassFrames() {
  if (glFx.raf) cancelAnimationFrame(glFx.raf);
  glFx.raf = 0;
  glFx.lastTs = 0;
  glFx.opacity = 0;
  recGlCanvas.style.display = "none";
}

function syncGlassFx() {
  const style = (settings && settings.taskbar_style) || "glass";
  const want = recognizing && style === "glass" && !glFx.failed;
  if (document.hidden) {
    glFx.active = false;
    if (glFx.ctx) stopGlassFrames();
    return;
  }
  if (!want) {
    glFx.active = false;
    return;
  }
  if (!glFx.ctx && !initGlassFx()) return;
  resizeGlassFx();
  glFx.active = true;
  if (!glFx.raf) {
    if (glFx.opacity <= 0) {
      glFx.linearU = glassGeometry().shoulder;
      glFx.opacity = 0;
    }
    recGlCanvas.style.display = "block";
    glFx.lastTs = 0;
    glFx.raf = requestAnimationFrame(glassFrame);
  }
}

document.addEventListener("visibilitychange", () => {
  syncGlassFx();
});

invoke("get_desk_state").then(applyState).catch((err) => console.error("load taskbar state failed", err));