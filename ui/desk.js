// 桌面歌词实现取自 cloudy (https://github.com/nya-owo/cloudy, AGPL-3.0)，由 InlayLyric 修改并优化并集尺寸换行动效与窗口预分配。

const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;

const $ = (id) => document.getElementById(id);
const root = document.documentElement;
const wrap = $("wrap");
const stage = $("stage");
const bodyEl = $("body");
let nowEl = $("now");
const tools = $("tools");

const STYLES = [
  ["glass", "深色胶囊"],
  ["light", "浅色胶囊"],
  ["outline", "白字描边"],
  ["color", "彩色描边"],
  ["plain", "无背景"],
];
const ACCENTS = [
  ["sakura", [255, 138, 176]],
  ["coral", [255, 136, 92]],
  ["lemon", [246, 210, 72]],
  ["mint", [74, 214, 160]],
  ["cyan", [56, 204, 214]],
  ["sky", [84, 164, 255]],
  ["grape", [168, 122, 255]],
  ["rose", [240, 72, 104]],
  ["snow", [255, 255, 255]],
  ["gold", [222, 186, 120]],
];
const WHITE = [255, 255, 255];
const BLACK = [0, 0, 0];
const THEME_ACCENT = [201, 111, 74];
const DEFAULT_LAMP = [56, 204, 214];
const H_ROOM = 808;
const V_ROOM = 600;

let settings = null;
let active = null;
let rendered = { sig: "", scroll: null, ghostCleanup: null, lastRect: null };
let dragStart = false;
let lastSize = { w: 0, h: 0 };
let capacitySig = "";
let activeFontFamily = "";
let transition = null;

function clamp(v, lo, hi) {
  return Math.min(hi, Math.max(lo, v));
}

function mix(a, b, t) {
  return [a[0] * (1 - t) + b[0] * t, a[1] * (1 - t) + b[1] * t, a[2] * (1 - t) + b[2] * t];
}

function luminance(c) {
  return (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) / 255;
}

function lumWithin(c, lo, hi) {
  const l = luminance(c);
  if (l > hi) return mix(c, BLACK, 1 - hi / l);
  if (l < lo) return mix(c, WHITE, (lo - l) / (1 - l));
  return c;
}

function css(c, a = 1) {
  const r = Math.round(c[0]);
  const g = Math.round(c[1]);
  const b = Math.round(c[2]);
  return `rgba(${r}, ${g}, ${b}, ${clamp(a, 0, 1)})`;
}

function accentRgb(colorId, coverRgb) {
  if (colorId === "cover") return coverRgb || DEFAULT_LAMP;
  if (colorId === "accent" || colorId === "theme") return THEME_ACCENT;
  if (/^#[0-9a-f]{6}$/i.test(colorId || "")) {
    return [
      parseInt(colorId.slice(1, 3), 16),
      parseInt(colorId.slice(3, 5), 16),
      parseInt(colorId.slice(5, 7), 16),
    ];
  }
  const preset = ACCENTS.find(([id]) => id === colorId);
  return preset ? preset[1] : DEFAULT_LAMP;
}

function lookOf(style, colorId, coverRgb) {
  let lamp = accentRgb(colorId, coverRgb);
  lamp = style === "light" || style === "color" ? lumWithin(lamp, 0, 0.45) : lumWithin(lamp, 0.3, 1);
  if (style === "light") {
    return {
      pill: css([250, 250, 252], 0.94),
      sung: css(mix(lamp, BLACK, 0.25)),
      unsung: css([20, 20, 24], 0.48),
      second: css([20, 20, 24], 0.6),
      edge: null,
    };
  }
  if (style === "outline") {
    return {
      pill: null,
      sung: css(mix(lamp, WHITE, 0.45)),
      unsung: css(WHITE),
      second: css(WHITE),
      edge: css(BLACK, 0.82),
    };
  }
  if (style === "color") {
    return {
      pill: null,
      sung: css(mix(lamp, BLACK, 0.1)),
      unsung: css(mix(lamp, WHITE, 0.55)),
      second: css(mix(lamp, BLACK, 0.2)),
      edge: css(WHITE),
    };
  }
  if (style === "plain") {
    return {
      pill: null,
      sung: css(mix(lamp, WHITE, 0.45)),
      unsung: css(WHITE, 0.62),
      second: css(mix(lamp, WHITE, 0.45), 0.9),
      edge: null,
    };
  }
  return {
    pill: css([16, 16, 20], 0.8),
    sung: css(mix(lamp, WHITE, 0.55)),
    unsung: css(WHITE, 0.5),
    second: css(WHITE, 0.62),
    edge: null,
  };
}

function isUpright(ch) {
  const cp = ch.codePointAt(0);
  return cp >= 0x2e80;
}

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

function progressAt(idx, pos) {
  if (!active || idx < 0 || !active.lines || !active.lines[idx]) return 0;
  const lines = active.lines;
  const line = lines[idx];
  const start = line.time_ms;
  let end;
  if (idx + 1 < lines.length) end = lines[idx + 1].time_ms;
  else if (active.duration_ms && active.duration_ms > start) end = active.duration_ms;
  else end = start + 6000;
  if (end <= start) end = start + 3000;
  return clamp((pos - start) / (end - start), 0, 1);
}

function currentTexts(idx) {
  if (!active) return { main: "InlayLyric", sub: "", reading: "" };
  const lines = active.lines || [];
  if (!lines.length || idx < 0) {
    return { main: active.title || "InlayLyric", sub: active.artist || "", reading: "" };
  }
  const line = lines[idx];
  let sub = "";
  if (settings.desk_trans && line.trans) sub = line.trans;
  else if (settings.desk_next && idx + 1 < lines.length) sub = lines[idx + 1].text;
  return {
    main: line.text || "",
    sub,
    reading: settings.desk_roman ? line.roman || "" : "",
  };
}

function applyLook() {
  const style = settings.desk_style || "glass";
  const scale = clamp(Number(settings.desk_scale) || 1, 0.5, 1.5);
  const coverRgb = active && active.cover_color ? active.cover_color : null;
  const look = lookOf(style, settings.desk_color || "cover", coverRgb);
  root.style.setProperty("--pill", look.pill || "transparent");
  root.style.setProperty("--sung", look.sung);
  root.style.setProperty("--unsung", look.unsung);
  root.style.setProperty("--second", look.second);
  root.style.setProperty("--edge", look.edge || "transparent");
  root.style.setProperty("--edge-w", look.edge ? `${Math.max(1.1, 32 * scale * 0.055)}px` : "0px");
  root.style.setProperty("--main-size", `${32 * scale}px`);
  root.style.setProperty("--sub-size", `${19 * scale}px`);
  root.style.setProperty("--reading-size", `${16 * scale}px`);
  root.style.setProperty("--opacity", String(clamp(Number(settings.desk_opacity ?? 1), 0.3, 1)));
  const selectedFont = (settings.desk_font || "").trim();
  const family = selectedFont
    ? `"${selectedFont.replace(/"/g, "")}", "Microsoft YaHei UI", "Segoe UI", sans-serif`
    : '"Microsoft YaHei UI", "Segoe UI", system-ui, sans-serif';
  root.style.setProperty("--family", family);
  if (family !== activeFontFamily) {
    activeFontFamily = family;
    if (document.fonts && document.fonts.ready) {
      document.fonts.ready.then(() => {
        capacitySig = "";
        rendered.sig = "";
        update();
      });
    }
  }
  const isWenkai = /WenKai/i.test(selectedFont);
  root.style.setProperty("--main-weight", isWenkai ? "400" : selectedFont ? "500" : "800");
  root.style.setProperty("--sub-weight", isWenkai ? "400" : selectedFont ? "500" : "700");
  const align = settings.desk_align || "center";
  const alignFlex = align === "left" ? "flex-start" : align === "right" ? "flex-end" : "center";
  const alignText = align === "left" ? "left" : align === "right" ? "right" : "center";
  root.style.setProperty("--align-flex", alignFlex);
  root.style.setProperty("--align-text", alignText);
  root.style.setProperty("--wrap-justify", alignFlex);
  document.body.classList.toggle("has-edge", !!look.edge);
  wrap.classList.toggle("align-left", align === "left");
  wrap.classList.toggle("align-right", align === "right");
  wrap.classList.toggle("vertical", !!settings.desk_vertical);
  wrap.classList.toggle("locked", !!settings.desk_locked);

  const styleEntry = STYLES.find(([id]) => id === style) || STYLES[0];
  $("styleName").textContent = styleEntry[1];
  $("btnVertical").title = settings.desk_vertical ? "横排显示" : "竖排显示";
  $("btnVertical").querySelector(".glyph").textContent = settings.desk_vertical ? "横" : "竖";
  const dot = $("styleDot");
  dot.style.background = look.sung;
  dot.style.borderColor = look.pill || look.edge || "rgba(255,255,255,.35)";
  return { look, scale };
}

function markDraggable(el) {
  el.setAttribute("data-tauri-drag-region", "");
  el.querySelectorAll("*").forEach((child) => child.setAttribute("data-tauri-drag-region", ""));
}

function fitHorizontal(el, baseSize, minRatio = 0.72) {
  el.style.fontSize = "";
  el.style.overflow = "hidden";
  el.style.textOverflow = "ellipsis";
  const natural = el.scrollWidth;
  if (natural > H_ROOM) {
    const next = Math.max(H_ROOM / natural * baseSize, baseSize * minRatio);
    el.style.fontSize = `${next}px`;
  }
}

function buildHorizontal(texts, look, scale) {
  const container = document.createElement("div");
  container.className = "now";
  container.id = "now";
  container.style.setProperty("--align-flex", getComputedStyle(root).getPropertyValue("--align-flex"));
  container.style.flexDirection = "column";

  if (texts.reading) {
    const el = document.createElement("div");
    el.className = "reading";
    el.textContent = texts.reading;
    container.appendChild(el);
    fitHorizontal(el, 16 * scale);
  }
  const mainWrap = document.createElement("div");
  mainWrap.className = "main";
  const viewport = document.createElement("div");
  viewport.className = "main-viewport";
  const inner = document.createElement("span");
  inner.className = "main-scroll";
  inner.textContent = texts.main;
  viewport.appendChild(inner);
  mainWrap.appendChild(viewport);
  container.appendChild(mainWrap);

  if (texts.sub) {
    const el = document.createElement("div");
    el.className = "sub";
    el.textContent = texts.sub;
    container.appendChild(el);
    fitHorizontal(el, 19 * scale);
  }
  return { container, mainViewport: viewport, mainInner: inner };
}

function buildVerticalColumn(text, color, size, weight, allowScroll) {
  const col = document.createElement("div");
  col.className = "col";
  const inner = document.createElement("div");
  inner.className = "col-inner";
  const chars = Array.from(text);
  let i = 0;
  while (i < chars.length) {
    const ch = chars[i];
    if (/\s/.test(ch)) {
      const sp = document.createElement("span");
      sp.className = "piece space";
      sp.style.height = `${size * 0.4}px`;
      inner.appendChild(sp);
      i++;
      continue;
    }
    if (isUpright(ch)) {
      const p = document.createElement("span");
      p.className = "piece";
      p.style.height = `${size * 1.12}px`;
      p.style.fontSize = `${size}px`;
      p.style.fontWeight = String(weight);
      p.style.color = color;
      p.textContent = ch;
      inner.appendChild(p);
      i++;
      continue;
    }
    let j = i;
    while (j < chars.length && !/\s/.test(chars[j]) && !isUpright(chars[j])) j++;
    const p = document.createElement("span");
    p.className = "piece sideways";
    p.style.fontSize = `${size}px`;
    p.style.fontWeight = String(weight);
    p.style.color = color;
    p.textContent = chars.slice(i, j).join("");
    inner.appendChild(p);
    i = j;
  }
  col.appendChild(inner);
  return { col, inner, allowScroll };
}

function buildVertical(texts, look, scale) {
  const container = document.createElement("div");
  container.className = "now vertical-now";
  container.id = "now";
  container.style.flexDirection = "row";
  const refs = { mainScroll: null };
  if (texts.sub) {
    const c = buildVerticalColumn(texts.sub, look.second, 19 * scale, 700, false);
    c.col.style.maxHeight = `${V_ROOM}px`;
    container.appendChild(c.col);
  }
  const main = buildVerticalColumn(texts.main, look.sung, 32 * scale, 800, true);
  container.appendChild(main.col);
  if (texts.reading) {
    const c = buildVerticalColumn(texts.reading, look.second, 16 * scale, 700, false);
    c.col.style.maxHeight = `${V_ROOM}px`;
    container.appendChild(c.col);
  }
  return { container, verticalMain: main };
}

function makeLayer(now, cls) {
  const layer = document.createElement("div");
  layer.className = `now-layer ${cls}`;
  layer.appendChild(now);
  return layer;
}

function setupScroll(built, vertical) {
  rendered.scroll = null;
  if (vertical) {
    const m = built.verticalMain;
    const total = m.inner.getBoundingClientRect().height;
    if (m.allowScroll && total > V_ROOM) {
      m.col.style.height = `${V_ROOM}px`;
      rendered.scroll = { kind: "vertical", inner: m.inner, max: total - V_ROOM };
    }
  } else {
    const vp = built.mainViewport;
    const inner = built.mainInner;
    const max = inner.scrollWidth - H_ROOM;
    if (max > 1) {
      vp.style.width = `${H_ROOM}px`;
      rendered.scroll = { kind: "horizontal", inner, max };
    }
  }
}

function cleanupTransition(t, resize) {
  if (!t) return;
  if (transition === t) transition = null;
  clearTimeout(t.timer);
  for (const anim of t.animations) {
    try {
      anim.cancel();
    } catch (_) {}
  }
  if (t.leavingLayer && t.leavingLayer.parentNode) t.leavingLayer.remove();
  if (t.enteringLayer) {
    if (t.newNow.parentNode !== bodyEl) bodyEl.appendChild(t.newNow);
    t.enteringLayer.remove();
  }
  bodyEl.style.width = "";
  bodyEl.style.height = "";
  nowEl = t.newNow;
  markDraggable(nowEl);
}

function finishTransition(resize = true) {
  if (transition) cleanupTransition(transition, resize);
}

function motionDisabled() {
  if (settings && settings.desk_still) return true;
  return window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function capacityKey() {
  const lines = (active && active.lines) || [];
  return JSON.stringify([
    active ? active.title : "",
    active ? active.artist : "",
    lines.length,
    active ? active.has_trans : false,
    active ? active.has_roman : false,
    settings ? settings.desk_style : "",
    settings ? settings.desk_scale : "",
    settings ? settings.desk_vertical : "",
    settings ? settings.desk_trans : "",
    settings ? settings.desk_roman : "",
    settings ? settings.desk_next : "",
    settings ? settings.desk_font : "",
  ]);
}

function measureCapacity(look, scale) {
  const vertical = !!settings.desk_vertical;
  const comp = getComputedStyle(bodyEl);
  const padX = (parseFloat(comp.paddingLeft) || 0) + (parseFloat(comp.paddingRight) || 0);
  const padY = (parseFloat(comp.paddingTop) || 0) + (parseFloat(comp.paddingBottom) || 0);
  const box = document.createElement("div");
  box.style.cssText =
    "position:absolute;left:0;top:0;width:max-content;visibility:hidden;pointer-events:none;display:flex;flex-direction:column;gap:3px;max-width:808px;";
  wrap.appendChild(box);
  const variants = [currentTexts(-1)];
  if (active && active.lines) {
    for (let i = 0; i < active.lines.length; i++) variants.push(currentTexts(i));
  }
  let maxW = 0;
  let maxH = 0;
  for (const texts of variants) {
    const built = vertical ? buildVertical(texts, look, scale) : buildHorizontal(texts, look, scale);
    built.container.removeAttribute("id");
    built.container.style.width = "max-content";
    box.appendChild(built.container);
    const rect = built.container.getBoundingClientRect();
    maxW = Math.max(maxW, rect.width);
    maxH = Math.max(maxH, rect.height);
  }
  box.remove();
  const bodyW = Math.ceil(maxW) + padX;
  const bodyH = Math.ceil(maxH) + padY;
  return { w: Math.max(300, bodyW + 20), h: bodyH + 47 };
}

async function render(idx, swap) {
  const { look, scale } = applyLook();
  const texts = currentTexts(idx);
  const vertical = !!settings.desk_vertical;
  const key = capacityKey();
  let capacityChanged = false;
  if (key !== capacitySig) {
    capacityChanged = true;
    const cap = measureCapacity(look, scale);
    await resizeWindowSize(cap.w, cap.h);
    capacitySig = key;
  }
  const animate = swap && !capacityChanged && !motionDisabled() && (settings.desk_motion || "roll") !== "none";
  finishTransition(false);
  const oldNow = nowEl;

  const built = vertical ? buildVertical(texts, look, scale) : buildHorizontal(texts, look, scale);
  built.container.classList.add("now");
  built.container.id = "now";
  nowEl = built.container;

  if (!animate || !oldNow) {
    if (oldNow) oldNow.replaceWith(built.container);
    else bodyEl.appendChild(built.container);
    setupScroll(built, vertical);
    markDraggable(built.container);
    return;
  }

  const oldBodyRect = bodyEl.getBoundingClientRect();
  const comp = getComputedStyle(bodyEl);
  const padX = (parseFloat(comp.paddingLeft) || 0) + (parseFloat(comp.paddingRight) || 0);
  const padY = (parseFloat(comp.paddingTop) || 0) + (parseFloat(comp.paddingBottom) || 0);
  const oldW = oldBodyRect.width;
  const oldH = oldBodyRect.height;

  const leavingLayer = makeLayer(oldNow, "leaving");
  const enteringLayer = makeLayer(built.container, "entering");
  bodyEl.appendChild(leavingLayer);
  bodyEl.appendChild(enteringLayer);
  bodyEl.style.width = `${oldW}px`;
  bodyEl.style.height = `${oldH}px`;
  setupScroll(built, vertical);

  const newNowRect = built.container.getBoundingClientRect();
  const newW = Math.max(1, newNowRect.width + padX);
  const newH = Math.max(1, newNowRect.height + padY);
  bodyEl.style.width = `${oldW}px`;
  bodyEl.style.height = `${oldH}px`;

  const t = { leavingLayer, enteringLayer, newNow: built.container, animations: [], timer: 0 };
  transition = t;

  if (!bodyEl.animate) {
    cleanupTransition(t, true);
    return;
  }

  const motion = settings.desk_motion || "roll";
  const ease = "cubic-bezier(0.22, 1, 0.36, 1)";
  const unionW = Math.max(oldW, newW);
  const unionH = Math.max(oldH, newH);
  const crossMs = 210;
  const growDur = unionW > oldW + 0.5 || unionH > oldH + 0.5
    ? (motion === "fade" ? 200 : 170)
    : 0;
  const shrinkDur = unionW > newW + 0.5 || unionH > newH + 0.5
    ? (motion === "fade" ? 200 : 180)
    : 0;
  const shrinkStart = motion === "fade" ? growDur + crossMs : 230;
  const total = Math.max(360, shrinkStart + shrinkDur, motion === "fade" ? 210 : 360);
  const animations = [];

  if (growDur > 0 && shrinkDur > 0) {
    animations.push(
      bodyEl.animate(
        [
          { width: `${oldW}px`, height: `${oldH}px`, offset: 0 },
          { width: `${unionW}px`, height: `${unionH}px`, offset: growDur / total },
          { width: `${unionW}px`, height: `${unionH}px`, offset: shrinkStart / total },
          { width: `${newW}px`, height: `${newH}px`, offset: 1 },
        ],
        { duration: total, easing: ease, fill: "both" }
      )
    );
  } else if (growDur > 0) {
    animations.push(
      bodyEl.animate(
        [
          { width: `${oldW}px`, height: `${oldH}px` },
          { width: `${newW}px`, height: `${newH}px` },
        ],
        { duration: growDur, easing: ease, fill: "both" }
      )
    );
  } else if (shrinkDur > 0) {
    animations.push(
      bodyEl.animate(
        [
          { width: `${oldW}px`, height: `${oldH}px`, offset: 0 },
          { width: `${oldW}px`, height: `${oldH}px`, offset: shrinkStart / total },
          { width: `${newW}px`, height: `${newH}px`, offset: 1 },
        ],
        { duration: total, easing: ease, fill: "both" }
      )
    );
  }

  if (motion === "fade") {
    animations.push(
      leavingLayer.animate(
        [
          { opacity: 1, transform: "translateY(0)" },
          { opacity: 0, transform: "translateY(-4px)" },
        ],
        { duration: 65, delay: growDur, easing: "ease-in", fill: "both" }
      )
    );
    enteringLayer.style.opacity = "0";
    animations.push(
      enteringLayer.animate(
        [
          { opacity: 0, transform: "translateY(6px)" },
          { opacity: 1, transform: "translateY(0)" },
        ],
        { duration: 140, delay: growDur + 70, easing: ease, fill: "both" }
      )
    );
  } else {
    const isBlur = motion === "blur";
    const dur = isBlur ? 320 : 280;
    const dist = (isBlur ? 16 : 24) * scale;
    const origin =
      settings.desk_align === "left"
        ? "left top"
        : settings.desk_align === "right"
          ? "right top"
          : "center top";
    leavingLayer.style.transformOrigin = origin;
    enteringLayer.style.transformOrigin = origin;
    if (isBlur) {
      animations.push(
        leavingLayer.animate(
          [
            { opacity: 1, transform: "translateY(0) scale(1)", filter: "blur(0px)" },
            { opacity: 0, transform: `translateY(${-dist}px) scale(.9)`, filter: "blur(5px)" },
          ],
          { duration: dur, easing: ease, fill: "both" }
        )
      );
      animations.push(
        enteringLayer.animate(
          [
            { opacity: 0, transform: `translateY(${dist}px) scale(.94)`, filter: "blur(5px)" },
            { opacity: 1, transform: "translateY(0) scale(1)", filter: "blur(0px)" },
          ],
          { duration: dur, delay: 10, easing: ease, fill: "both" }
        )
      );
    } else {
      // 向上滚阶：下一句从下方放大上移成主行，旧主行上移缩小淡出，两者同时进行不留透明空档。
      animations.push(
        leavingLayer.animate(
          [
            { opacity: 1, transform: "translateY(0) scale(1)" },
            { opacity: 0, transform: `translateY(${-dist}px) scale(.78)` },
          ],
          { duration: dur, easing: ease, fill: "both" }
        )
      );
      animations.push(
        enteringLayer.animate(
          [
            { opacity: .38, transform: `translateY(${dist}px) scale(.7)` },
            { opacity: 1, transform: "translateY(0) scale(1)" },
          ],
          { duration: dur, delay: 15, easing: ease, fill: "both" }
        )
      );
    }
  }
  t.animations = animations;
  t.timer = setTimeout(() => {
    if (transition === t) cleanupTransition(t, true);
  }, total + 30);
}

function updateScroll(idx, pos) {
  const sc = rendered.scroll;
  if (!sc) return;
  const p = progressAt(idx, pos);
  const shift = sc.max * p;
  if (sc.kind === "horizontal") sc.inner.style.transform = `translateX(${-shift}px)`;
  else sc.inner.style.transform = `translateY(${-shift}px)`;
}

function update() {
  if (!settings) return;
  const idx = lineAt(nowPos());
  const texts = currentTexts(idx);
  const sig = JSON.stringify([
    active ? active.anchor_wall_ms : 0,
    active ? active.anchor_offset_ms : 0,
    active ? active.playing : true,
    active ? active.source : "",
    active ? active.title : "",
    active ? active.artist : "",
    active ? active.cover_color : null,
    active ? active.lines.length : 0,
    idx,
    texts.main,
    texts.sub,
    texts.reading,
    settings.desk_style,
    settings.desk_color,
    settings.desk_scale,
    settings.desk_opacity,
    settings.desk_align,
    settings.desk_vertical,
    settings.desk_still,
    settings.desk_motion,
    settings.desk_font,
    settings.desk_trans,
    settings.desk_roman,
    settings.desk_next,
    settings.offset_ms,
  ]);
  if (sig !== rendered.sig) {
    const first = rendered.sig === "";
    rendered.sig = sig;
    render(idx, !first).catch((err) => console.error("render failed", err));
  }
  updateScroll(idx, nowPos());
}

function pushState(payload) {
  if (!payload) return;
  settings = payload.settings;
  active = payload.active;
  update();
}

async function refresh() {
  try {
    pushState(await invoke("get_desk_state"));
  } catch (err) {
    console.error("get_desk_state failed", err);
  }
}

async function patch(values) {
  try {
    const st = await invoke("patch_desk_settings", { patch: values });
    pushState(st);
  } catch (err) {
    console.error("patch_desk_settings failed", err);
  }
}

function resizeWindowSize(wrapW, wrapH) {
  const w = Math.max(220, Math.ceil(wrapW) + 2);
  const h = Math.max(60, Math.ceil(wrapH) + 2);
  if (Math.abs(w - lastSize.w) < 2 && Math.abs(h - lastSize.h) < 2) return Promise.resolve();
  lastSize = { w, h };
  return invoke("desk_resize", { width: w, height: h }).catch(() => {});
}

async function onToolClick(e) {
  const btn = e.target.closest("button[data-act]");
  if (!btn || !settings) return;
  const act = btn.dataset.act;
  if (act === "style") {
    const current = STYLES.findIndex(([id]) => id === settings.desk_style);
    const next = STYLES[(current + 1) % STYLES.length][0];
    await patch({ desk_style: next });
  } else if (act === "smaller" || act === "larger") {
    const delta = act === "smaller" ? -0.1 : 0.1;
    const next = Math.round(clamp((Number(settings.desk_scale) || 1) + delta, 0.5, 1.5) * 10) / 10;
    await patch({ desk_scale: next });
  } else if (act === "vertical") {
    await patch({ desk_vertical: !settings.desk_vertical });
  } else if (act === "more") {
    invoke("show_settings_window", { section: "desk" }).catch(() => {});
  } else if (act === "lock") {
    await patch({ desk_locked: true });
  } else if (act === "close") {
    await patch({ desk_lyrics: false });
  }
}

function bindInteractions() {
  tools.addEventListener("click", onToolClick);
  stage.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || e.target.closest("button")) return;
    dragStart = true;
    invoke("desk_start_drag").catch(() => {});
  });
  window.addEventListener("pointerup", () => {
    if (!dragStart) return;
    dragStart = false;
    setTimeout(() => invoke("save_desk_position").catch(() => {}), 120);
  });
  window.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    invoke("show_settings_window", { section: "desk" }).catch(() => {});
  });
}

async function init() {
  bindInteractions();
  await listen("desk-state", (event) => pushState(event.payload));
  await listen("settings-changed", () => {
    capacitySig = "";
    invoke("get_desk_state").then(pushState).catch(() => {});
  });
  await refresh();
  setInterval(update, 40);
  if (document.fonts && document.fonts.ready) {
    document.fonts.ready.then(refreshCapacity);
  }
}

function refreshCapacity() {
  capacitySig = "";
  const idx = lineAt(nowPos());
  render(idx, false).catch((err) => console.error("render failed", err));
}

window.addEventListener("DOMContentLoaded", init);
if (document.fonts) {
  document.fonts.addEventListener("loadingdone", () => {
    if (!settings) return;
    rendered.sig = "";
    capacitySig = "";
    update();
  });
}