const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;

let settings = null;
let lastOutcome = null;
let lastOutcomeSig = "";
let openCombo = null;
let hotkeyCapturing = false;
let updateInfo = null;
let updateCheckedAt = 0;

function outcomeSignature(outcome) {
  if (!outcome) return "";
  const m = outcome.matched;
  return [
    m ? m.provider : "",
    m ? m.title : "",
    m ? m.artist : "",
    m && m.play_offset_ms != null ? m.play_offset_ms : "",
    outcome.message || "",
    outcome.sample_seconds ?? "",
    outcome.elapsed_ms ?? "",
    outcome.lyrics && outcome.lyrics.lines ? outcome.lyrics.lines.length : 0,
  ].join("|");
}

async function syncLastOutcome() {
  try {
    const latest = await invoke("get_last_outcome");
    if (!latest) return;
    const sig = outcomeSignature(latest);
    if (sig && sig === lastOutcomeSig) return;
    renderOutcome(latest);
  } catch (_) {}
}

const $ = (id) => document.getElementById(id);

const FONT_OPTIONS = [
  { value: "", label: "默认" },
  { value: "Noto Sans SC", label: "思源黑体" },
  { value: "LXGW WenKai GB Lite", label: "霞鹜文楷" },
];

function populateFontSelect(select) {
  select.innerHTML = "";
  for (const item of FONT_OPTIONS) {
    const option = document.createElement("option");
    option.value = item.value;
    option.textContent = item.label;
    select.appendChild(option);
  }
}

function bindFontSelect(select, value) {
  const current = String(value || "").trim();
  select.value = FONT_OPTIONS.some((item) => item.value === current) ? current : "";
}

function initFontSelects() {
  for (const id of ["desk_font", "taskbar_font_family"]) {
    populateFontSelect($(id));
  }
}

function listItems(list) {
  return [...list.children].filter((el) => el.classList.contains("sort-item"));
}

function listOrder(list) {
  return listItems(list).map((el) => el.dataset.key);
}

function applyListOrder(list, order) {
  const keys = Array.isArray(order) ? order : [];
  const rank = (key) => {
    const index = keys.indexOf(key);
    return index === -1 ? keys.length : index;
  };
  listItems(list)
    .map((el, index) => ({ el, index }))
    .sort((a, b) => rank(a.el.dataset.key) - rank(b.el.dataset.key) || a.index - b.index)
    .forEach(({ el }) => list.appendChild(el));
}

function makeSortable(list) {
  let drag = null;

  list.addEventListener("pointerdown", (event) => {
    const handle = event.target.closest(".drag-handle");
    if (!handle || (event.pointerType === "mouse" && event.button !== 0)) return;
    const item = handle.closest(".sort-item");
    if (!item) return;
    event.preventDefault();
    drag = { item, handle, pointerId: event.pointerId };
    item.classList.add("dragging");
    try {
      handle.setPointerCapture(event.pointerId);
    } catch (_) {}
  });

  list.addEventListener("pointermove", (event) => {
    if (!drag || event.pointerId !== drag.pointerId) return;
    const siblings = listItems(list).filter((el) => el !== drag.item);
    const target = siblings.find((el) => {
      const rect = el.getBoundingClientRect();
      return event.clientY < rect.top + rect.height / 2;
    });
    if (target) {
      if (drag.item.nextElementSibling !== target) list.insertBefore(drag.item, target);
    } else if (list.lastElementChild !== drag.item) {
      list.appendChild(drag.item);
    }
  });

  const finishDrag = (event) => {
    if (!drag) return;
    if (event && event.pointerId !== undefined && event.pointerId !== drag.pointerId) return;
    drag.item.classList.remove("dragging");
    try {
      drag.handle.releasePointerCapture(drag.pointerId);
    } catch (_) {}
    drag = null;
    scheduleAutoSave();
  };
  list.addEventListener("pointerup", finishDrag);
  list.addEventListener("pointercancel", finishDrag);
  window.addEventListener("blur", finishDrag);

  list.addEventListener("keydown", (event) => {
    const handle = event.target.closest(".drag-handle");
    if (!handle || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
    const item = handle.closest(".sort-item");
    if (!item) return;
    const sibling = event.key === "ArrowUp" ? item.previousElementSibling : item.nextElementSibling;
    if (!sibling || !sibling.classList.contains("sort-item")) return;
    event.preventDefault();
    if (event.key === "ArrowUp") list.insertBefore(item, sibling);
    else list.insertBefore(sibling, item);
    handle.focus();
    scheduleAutoSave();
  });
}

function closeOpenCombo(restoreFocus) {
  if (!openCombo) return;
  const { button, popup } = openCombo;
  openCombo = null;
  popup.classList.add("hidden");
  button.setAttribute("aria-expanded", "false");
  button.removeAttribute("aria-activedescendant");
  if (restoreFocus) button.focus();
}

function initCombos() {
  for (const select of document.querySelectorAll("main select")) {
    if (select.closest(".combo")) continue;

    const combo = document.createElement("div");
    combo.className = "combo";
    select.parentNode.insertBefore(combo, select);
    combo.appendChild(select);
    select.classList.add("combo-native");
    select.tabIndex = -1;
    select.setAttribute("aria-hidden", "true");

    const button = document.createElement("button");
    button.type = "button";
    button.className = "combo-button";
    button.setAttribute("aria-haspopup", "listbox");
    button.setAttribute("aria-expanded", "false");
    const ariaLabel = select.getAttribute("aria-label");
    if (ariaLabel) button.setAttribute("aria-label", ariaLabel);

    const valueEl = document.createElement("span");
    valueEl.className = "combo-value";
    const chevron = document.createElement("span");
    chevron.className = "combo-chevron";
    chevron.innerHTML =
      '<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M2.5 4.5 6 8l3.5-3.5"/></svg>';
    button.append(valueEl, chevron);
    combo.appendChild(button);

    const popup = document.createElement("div");
    popup.className = "combo-popup hidden";
    popup.id = `combo-popup-${select.id}`;
    popup.setAttribute("role", "listbox");
    document.body.appendChild(popup);

    let activeIndex = -1;

    const sync = () => {
      const opt = select.options[select.selectedIndex];
      valueEl.textContent = opt ? opt.textContent : "";
      button.disabled = select.disabled;
    };
    combo._syncCombo = sync;

    const items = () => [...popup.querySelectorAll(".combo-item")];

    const setActive = (index) => {
      const list = items();
      if (!list.length) return;
      activeIndex = Math.max(0, Math.min(list.length - 1, index));
      list.forEach((el, i) => el.classList.toggle("active", i === activeIndex));
      list[activeIndex].scrollIntoView({ block: "nearest" });
      button.setAttribute("aria-activedescendant", list[activeIndex].id);
    };

    const choose = (index) => {
      const opt = select.options[index];
      if (!opt) return;
      const changed = select.selectedIndex !== index;
      select.selectedIndex = index;
      sync();
      closeOpenCombo(true);
      if (changed) select.dispatchEvent(new Event("change", { bubbles: true }));
    };

    const build = () => {
      popup.innerHTML = "";
      [...select.options].forEach((opt, index) => {
        const item = document.createElement("div");
        item.className = "combo-item";
        item.id = `${popup.id}-item-${index}`;
        item.setAttribute("role", "option");
        item.setAttribute("aria-selected", opt.index === select.selectedIndex ? "true" : "false");
        if (opt.index === select.selectedIndex) item.classList.add("selected");
        item.textContent = opt.textContent;
        item.addEventListener("pointerdown", (event) => event.preventDefault());
        item.addEventListener("click", () => choose(index));
        item.addEventListener("pointerenter", () => setActive(index));
        popup.appendChild(item);
      });
    };

    const position = () => {
      const rect = button.getBoundingClientRect();
      popup.style.minWidth = `${Math.max(rect.width, 160)}px`;
      popup.style.maxWidth = `${Math.max(window.innerWidth - 16, 200)}px`;
      const popupHeight = popup.offsetHeight;
      const left = Math.max(8, Math.min(rect.left, window.innerWidth - popup.offsetWidth - 8));
      popup.style.left = `${left}px`;
      const spaceBelow = window.innerHeight - rect.bottom - 8;
      const spaceAbove = rect.top - 8;
      if (spaceBelow < popupHeight && spaceAbove > spaceBelow) {
        popup.style.top = `${Math.max(8, rect.top - popupHeight - 4)}px`;
      } else {
        popup.style.top = `${rect.bottom + 4}px`;
      }
    };

    const open = (startIndex) => {
      if (select.disabled) return;
      if (openCombo && openCombo.popup !== popup) closeOpenCombo(false);
      build();
      popup.classList.remove("hidden");
      position();
      openCombo = { button, popup, select, choose, setActive, items };
      button.setAttribute("aria-expanded", "true");
      setActive(typeof startIndex === "number" ? startIndex : Math.max(0, select.selectedIndex));
    };

    const isOpen = () => openCombo && openCombo.popup === popup;

    button.addEventListener("click", () => {
      if (isOpen()) closeOpenCombo(true);
      else open();
    });

    button.addEventListener("keydown", (event) => {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        if (!isOpen()) {
          open();
          return;
        }
        setActive(activeIndex + (event.key === "ArrowDown" ? 1 : -1));
      } else if ((event.key === "Enter" || event.key === " ") && isOpen()) {
        event.preventDefault();
        choose(activeIndex);
      } else if (event.key === "Escape" && isOpen()) {
        event.preventDefault();
        closeOpenCombo(true);
      } else if (event.key === "Home" && isOpen()) {
        event.preventDefault();
        setActive(0);
      } else if (event.key === "End" && isOpen()) {
        event.preventDefault();
        setActive(items().length - 1);
      } else if (event.key === "Tab") {
        closeOpenCombo(false);
      }
    });

    document.addEventListener(
      "pointerdown",
      (event) => {
        if (!isOpen()) return;
        if (popup.contains(event.target) || button.contains(event.target)) return;
        closeOpenCombo(false);
      },
      true
    );

    sync();
  }

  window.addEventListener("resize", () => closeOpenCombo(false));
  window.addEventListener(
    "scroll",
    (event) => {
      if (openCombo && event.target instanceof Node && openCombo.popup.contains(event.target)) return;
      closeOpenCombo(false);
    },
    true
  );
}

function syncCombos() {
  document.querySelectorAll(".combo").forEach((combo) => {
    if (combo._syncCombo) combo._syncCombo();
  });
}

function updateRangeFill(el) {
  const min = Number(el.min || 0);
  const max = Number(el.max || 100);
  const value = Number(el.value);
  const pct = max > min ? Math.max(0, Math.min(100, ((value - min) / (max - min)) * 100)) : 0;
  el.style.setProperty("--fill", pct + "%");
}

function syncRanges() {
  document.querySelectorAll('input[type="range"]').forEach(updateRangeFill);
}

function escapeHtml(text) {
  return String(text ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[c]));
}

async function loadDevices() {
  const select = $("device");
  const current = settings ? settings.device : select.value;
  const devices = await invoke("list_devices");
  select.innerHTML = "";
  const auto = document.createElement("option");
  auto.value = "";
  auto.textContent = "跟随系统默认输出";
  select.appendChild(auto);
  for (const dev of devices) {
    const opt = document.createElement("option");
    opt.value = dev.name;
    opt.textContent = dev.name + (dev.is_default ? "（当前默认）" : "");
    select.appendChild(opt);
  }
  const exists = [...select.options].some((o) => o.value === current);
  select.value = exists ? current : "";
  syncCombos();
}

function isHexColor(value) {
  return /^#[0-9a-f]{6}$/i.test(String(value || ""));
}

function bindDeskSettings(s) {
  $("desk_lyrics").checked = !!s.desk_lyrics;
  $("desk_locked").checked = !!s.desk_locked;
  $("desk_style").value = s.desk_style || "glass";
  const color = s.desk_color || "cover";
  const custom = isHexColor(color);
  const customHex = custom ? color : "#c96f4a";
  $("desk_color").value = custom ? "custom" : color;
  $("desk_color_custom").dataset.hex = customHex;
  $("desk_color_custom").style.background = customHex;
  $("deskCustomRow").classList.toggle("hidden", !custom);
  $("desk_align").value = s.desk_align || "center";
  $("desk_motion").value = s.desk_motion || "roll";
  bindFontSelect($("desk_font"), s.desk_font || "");
  $("desk_scale").value = s.desk_scale ?? 1;
  $("deskScaleLabel").textContent = Math.round(Number(s.desk_scale ?? 1) * 100) + "%";
  $("desk_opacity").value = s.desk_opacity ?? 1;
  $("deskOpacityLabel").textContent = Math.round(Number(s.desk_opacity ?? 1) * 100) + "%";
  $("desk_vertical").checked = !!s.desk_vertical;
  $("desk_trans").checked = !!s.desk_trans;
  $("desk_roman").checked = !!s.desk_roman;
  $("desk_next").checked = !!s.desk_next;
  syncCombos();
  syncRanges();
}

function readSegment(name) {
  const el = document.querySelector(`input[type="radio"][name="${name}"]:checked`);
  return el ? el.value : "";
}

function setSegment(name, value) {
  const target = String(value);
  for (const el of document.querySelectorAll(`input[type="radio"][name="${name}"]`)) {
    el.checked = el.value === target;
  }
}

const TASKBAR_TEXT_PRESETS = {
  glass: [
    { value: "orig", label: "原版", hex: "#F7FAFF" },
    { value: "pearl", label: "珍珠白", hex: "#EEF2F7" },
    { value: "pure", label: "纯白", hex: "#FFFFFF" },
    { value: "silver", label: "雾银", hex: "#D9DFE8" },
  ],
  ceramic: [
    { value: "orig", label: "原版", hex: "#4B4E52" },
    { value: "graphite", label: "石墨灰", hex: "#36393E" },
    { value: "ink", label: "墨黑", hex: "#23262B" },
    { value: "soft", label: "中灰", hex: "#5B6068" },
  ],
};

// 主题 + 质感 → 底座字段映射。
const TEXTURE_BASE = {
  glass: { flat: "b", raised: "c" },
  ceramic: { flat: "orig", raised: "opt" },
};

function baseFor(style, texture) {
  const byStyle = TEXTURE_BASE[style] || TEXTURE_BASE.glass;
  return byStyle[texture] || byStyle.flat;
}

const TASKBAR_TIER_LABELS = ["极小", "小", "标准", "大", "极大"];

const TASKBAR_TIER_SLIDERS = {
  taskbar_height: { tiers: [24, 28, 32, 36, 40], labels: TASKBAR_TIER_LABELS, labelId: "taskbarHeightLabel" },
  taskbar_width: { tiers: [160, 200, 240, 280, 320], labels: TASKBAR_TIER_LABELS, labelId: "taskbarWidthLabel" },
  taskbar_font_pct: { tiers: [30, 34, 38, 42, 46], labels: TASKBAR_TIER_LABELS, labelId: "taskbarFontPctLabel" },
};

function tierIndex(id) {
  const spec = TASKBAR_TIER_SLIDERS[id];
  return Math.min(spec.tiers.length - 1, Math.max(0, Math.round(Number($(id).value) || 0)));
}

function syncTierLabel(id) {
  const spec = TASKBAR_TIER_SLIDERS[id];
  const index = tierIndex(id);
  $(spec.labelId).textContent = spec.labels[index];
  return spec.tiers[index];
}

function bindTierSlider(id, value) {
  const spec = TASKBAR_TIER_SLIDERS[id];
  let best = 0;
  for (let i = 1; i < spec.tiers.length; i++) {
    if (Math.abs(spec.tiers[i] - value) < Math.abs(spec.tiers[best] - value)) best = i;
  }
  $(id).value = best;
  syncTierLabel(id);
}

function syncTaskbarCustomRow() {
  $("taskbarCustomRow").classList.toggle("hidden", $("taskbar_pos").value !== "custom");
}

function syncThemePanels() {
  const style = readSegment("taskbar_style") || "glass";
  const glass = style === "glass";
  document.querySelectorAll(".glass-only").forEach((el) => el.classList.toggle("hidden", !glass));
  document.querySelectorAll(".ceramic-only").forEach((el) => el.classList.toggle("hidden", glass));
  $("glassTextSwatches").classList.toggle("hidden", !glass);
  $("ceramicTextSwatches").classList.toggle("hidden", glass);
}

function buildTextSwatches() {
  for (const theme of ["glass", "ceramic"]) {
    const container = $(theme === "glass" ? "glassTextSwatches" : "ceramicTextSwatches");
    container.innerHTML = "";
    for (const preset of TASKBAR_TEXT_PRESETS[theme]) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "swatch";
      btn.dataset.preset = preset.value;
      btn.style.setProperty("--sw", preset.hex);
      btn.setAttribute("aria-label", `${preset.label} ${preset.hex}`);
      btn.innerHTML = '<span class="sw-check">✓</span>';
      btn.addEventListener("click", () => selectTextPreset(theme, preset.value));
      container.appendChild(btn);
    }
    const custom = document.createElement("button");
    custom.type = "button";
    custom.className = "swatch swatch-custom";
    custom.setAttribute("aria-label", "自定义颜色");
    custom.addEventListener("click", () => openTaskbarColorPicker(theme));
    container.appendChild(custom);
  }
}

function syncTextSwatches() {
  if (!settings) return;
  for (const theme of ["glass", "ceramic"]) {
    const container = $(theme === "glass" ? "glassTextSwatches" : "ceramicTextSwatches");
    const key = theme === "glass" ? settings.taskbar_glass_text : settings.taskbar_ceramic_text;
    const customHex = theme === "glass" ? settings.taskbar_glass_text_custom : settings.taskbar_ceramic_text_custom;
    container.querySelectorAll(".swatch[data-preset]").forEach((el) => {
      el.classList.toggle("selected", el.dataset.preset === key);
    });
    const customWrap = container.querySelector(".swatch-custom");
    const isCustom = key === "custom";
    customWrap.classList.toggle("selected", isCustom);
    if (isCustom && customHex) {
      customWrap.style.background = customHex;
    } else {
      customWrap.style.background = "";
    }
  }
}

function selectTextPreset(theme, preset) {
  if (theme === "glass") patchDesk({ taskbar_glass_text: preset });
  else patchDesk({ taskbar_ceramic_text: preset });
}

/* ---------- 页内自定义颜色取色（不调用系统对话框） ---------- */

const colorPicker = { target: null, current: "#888888", hex: "#888888" };

function hexToRgbLocal(hex) {
  const m = /^#([0-9a-f]{6})$/i.exec(String(hex || ""));
  if (!m) return null;
  const n = parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function hslToHex(h, s, l) {
  s /= 100;
  l /= 100;
  const k = (n) => (n + h / 30) % 12;
  const a = s * Math.min(l, 1 - l);
  const f = (n) => l - a * Math.max(-1, Math.min(k(n) - 3, Math.min(9 - k(n), 1)));
  const to = (x) => Math.round(255 * x).toString(16).padStart(2, "0");
  return `#${to(f(0))}${to(f(8))}${to(f(4))}`;
}

function hexToHsl(hex) {
  const rgb = hexToRgbLocal(hex);
  if (!rgb) return { h: 0, s: 0, l: 50 };
  const [r, g, b] = rgb.map((v) => v / 255);
  const mx = Math.max(r, g, b);
  const mn = Math.min(r, g, b);
  const l = (mx + mn) / 2;
  const d = mx - mn;
  let h = 0;
  let s = 0;
  if (d) {
    s = l > 0.5 ? d / (2 - mx - mn) : d / (mx + mn);
    if (mx === r) h = (g - b) / d + (g < b ? 6 : 0);
    else if (mx === g) h = (b - r) / d + 2;
    else h = (r - g) / d + 4;
    h *= 60;
  }
  return { h: Math.round(h), s: Math.round(s * 100), l: Math.round(l * 100) };
}

function syncColorPickerTracks() {
  const h = Number($("cpHue").value) || 0;
  const s = Number($("cpSat").value) || 0;
  const l = Number($("cpLight").value) || 50;
  $("cpHue").style.setProperty("--cp-track", "linear-gradient(to right, #ff3b30, #ffcc00, #34c759, #00c7be, #007aff, #af52de, #ff2d55, #ff3b30)");
  $("cpSat").style.setProperty("--cp-track", `linear-gradient(to right, hsl(${h}, 0%, ${l}%), hsl(${h}, 100%, ${l}%))`);
  $("cpLight").style.setProperty("--cp-track", `linear-gradient(to right, #000000, hsl(${h}, ${s}%, 50%), #ffffff)`);
}

function pickerSyncFromSliders() {
  colorPicker.hex = hslToHex(Number($("cpHue").value), Number($("cpSat").value), Number($("cpLight").value));
  $("cpHex").value = colorPicker.hex;
  $("cpNew").style.background = colorPicker.hex;
  syncColorPickerTracks();
}

function pickerSyncFromHex() {
  let hex = $("cpHex").value.trim();
  if (hex && !hex.startsWith("#")) hex = "#" + hex;
  if (!/^#[0-9a-fA-F]{6}$/.test(hex)) return;
  colorPicker.hex = hex.toLowerCase();
  const { h, s, l } = hexToHsl(hex);
  $("cpHue").value = h;
  $("cpSat").value = s;
  $("cpLight").value = l;
  $("cpNew").style.background = colorPicker.hex;
  syncColorPickerTracks();
}

function openColorPicker(target, current) {
  colorPicker.target = target;
  colorPicker.current = /^#[0-9a-fA-F]{6}$/.test(current) ? current : "#888888";
  colorPicker.hex = colorPicker.current;
  const { h, s, l } = hexToHsl(colorPicker.current);
  $("cpHue").value = h;
  $("cpSat").value = s;
  $("cpLight").value = l;
  $("cpHex").value = colorPicker.current;
  $("cpOld").style.background = colorPicker.current;
  $("cpNew").style.background = colorPicker.current;
  syncColorPickerTracks();
  $("colorPickerBackdrop").classList.remove("hidden");
}

function closeColorPicker() {
  colorPicker.target = null;
  $("colorPickerBackdrop").classList.add("hidden");
}

function openTaskbarColorPicker(theme) {
  const preset = (TASKBAR_TEXT_PRESETS[theme] || []).find((p) => p.value === settings[`taskbar_${theme}_text`]);
  const custom = settings[`taskbar_${theme}_text_custom`];
  const current = settings[`taskbar_${theme}_text`] === "custom" && custom ? custom : preset ? preset.hex : "#888888";
  openColorPicker({ kind: "taskbar", theme }, current);
}

function openDeskColorPicker() {
  openColorPicker({ kind: "desk" }, isHexColor(settings.desk_color) ? settings.desk_color : "#c96f4a");
}

function confirmColorPicker() {
  if (!colorPicker.target) return;
  if (colorPicker.target.kind === "taskbar") {
    const t = colorPicker.target.theme;
    patchDesk({ [`taskbar_${t}_text`]: "custom", [`taskbar_${t}_text_custom`]: colorPicker.hex });
  } else {
    patchDesk({ desk_color: colorPicker.hex });
  }
  closeColorPicker();
}

/* ---------- 全局快捷键捕获 ---------- */

const HOTKEY_KEY_ALIASES = {
  " ": "Space",
  Tab: "Tab",
  Escape: "Esc",
  Enter: "Enter",
  Backspace: "Backspace",
  Delete: "Delete",
  Insert: "Insert",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
};

const HOTKEY_MOD_KEYS = { Control: "ctrl", Alt: "alt", Shift: "shift", Meta: "meta" };

function hotkeyHint(msg) {
  const box = $("hotkeyHint");
  if (msg) {
    box.textContent = msg;
    box.classList.remove("hidden");
  } else {
    box.classList.add("hidden");
  }
}

function normalizeHotkeyKey(key) {
  if (HOTKEY_KEY_ALIASES[key]) return HOTKEY_KEY_ALIASES[key];
  if (/^F\d{1,2}$/.test(key)) {
    const n = Number(key.slice(1));
    if (n >= 1 && n <= 24) return `F${n}`;
    return null;
  }
  if (key.length === 1) {
    if (/[a-zA-Z0-9]/.test(key)) return key.toUpperCase();
    if (/[-=,./`[\]\\;']/.test(key)) return key;
    return null;
  }
  return null;
}

function buildHotkeySequence(event) {
  const hasMod = event.ctrlKey || event.altKey || event.shiftKey || event.metaKey;
  if (!hasMod) return { ok: false, reason: "需要至少一个修饰键（Ctrl / Alt / Shift / Win）" };
  const main = normalizeHotkeyKey(event.key);
  if (!main) return { ok: false, reason: "无法识别该按键，请换一个按键" };
  const mods = [];
  if (event.ctrlKey) mods.push("Ctrl");
  if (event.altKey) mods.push("Alt");
  if (event.shiftKey) mods.push("Shift");
  if (event.metaKey) mods.push("Win");
  return { ok: true, sequence: [...mods, main].join("+") };
}

function startHotkeyCapture() {
  hotkeyCapturing = true;
  $("hotkeyCapture").classList.add("capturing");
  $("hotkey").placeholder = "请按下组合键…";
  hotkeyHint("");
  $("hotkey").focus();
}

function stopHotkeyCapture(restore) {
  hotkeyCapturing = false;
  $("hotkeyCapture").classList.remove("capturing");
  if (restore) $("hotkey").value = settings ? settings.hotkey || "" : "";
  $("hotkey").placeholder = "点击录入快捷键";
}

function onHotkeyKeydown(event) {
  if (!hotkeyCapturing) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.key === "Escape") {
    stopHotkeyCapture(true);
    return;
  }
  if (HOTKEY_MOD_KEYS[event.key]) return;
  const parsed = buildHotkeySequence(event);
  if (!parsed.ok) {
    hotkeyHint(parsed.reason);
    return;
  }
  hotkeyHint("");
  $("hotkey").value = parsed.sequence;
  stopHotkeyCapture(false);
  patchDesk({ hotkey: parsed.sequence });
}

function clearHotkey() {
  stopHotkeyCapture(true);
  $("hotkey").value = "";
  hotkeyHint("");
  patchDesk({ hotkey: "" });
}

function bindTaskbarSettings(s) {
  $("taskbar_lyrics").checked = !!s.taskbar_lyrics;
  $("taskbar_show_icon").checked = s.taskbar_show_icon !== false;
  $("taskbar_text_center").checked = s.taskbar_text_center !== false;
  setSegment("taskbar_style", s.taskbar_style || "glass");
  setSegment("taskbar_valign", s.taskbar_valign || "center");
  $("taskbar_pos").value = s.taskbar_pos || "after_icons";
  syncTaskbarCustomRow();
  const ratio = Number(s.taskbar_custom_ratio);
  const pct = Math.round((Number.isFinite(ratio) ? ratio : 0.5) * 100);
  const slider = $("taskbar_custom_ratio");
  if (document.activeElement !== slider) {
    slider.value = pct;
    $("taskbarCustomLabel").textContent = `${pct}%`;
  }
  bindTierSlider("taskbar_width", Number(s.taskbar_width ?? 240));
  bindTierSlider("taskbar_height", Number(s.taskbar_height ?? 32));
  bindTierSlider("taskbar_font_pct", Number(s.taskbar_font_pct ?? 38));
  bindFontSelect($("taskbar_font_family"), s.taskbar_font_family || "");
  setSegment("taskbar_motion", s.taskbar_motion || "slide");
  $("taskbar_opacity").value = s.taskbar_opacity ?? 1;
  $("taskbarOpacityLabel").textContent = `${Math.round(Number(s.taskbar_opacity ?? 1) * 100)}%`;
  setSegment("taskbar_texture", s.taskbar_texture || "flat");
  syncThemePanels();
  syncTextSwatches();
  syncTaskbarPreview();
  syncCombos();
  syncRanges();
}

function syncTaskbarPreview() {
  const pill = $("livePreviewPill");
  const cover = $("livePreviewCover");
  const text = $("livePreviewText");
  if (!pill || !cover || !text) return;
  const style = readSegment("taskbar_style") || "glass";
  const isGlass = style === "glass";
  const h = syncTierLabel("taskbar_height");
  const w = syncTierLabel("taskbar_width");
  const pct = syncTierLabel("taskbar_font_pct");
  const opacity = Number($("taskbar_opacity").value) || 1;
  const showIcon = $("taskbar_show_icon").checked;
  const centered = $("taskbar_text_center").checked;
  const fontFamily = $("taskbar_font_family").value;

  pill.classList.toggle("pill-glass", isGlass);
  pill.classList.toggle("pill-ceramic", !isGlass);
  pill.classList.toggle("centered", centered);
  const texture = readSegment("taskbar_texture") || "flat";
  pill.dataset.base = baseFor(style, texture);
  pill.style.height = `${h}px`;
  pill.style.width = `${Math.min(w, 420)}px`;
  pill.style.paddingLeft = `${Math.round(h * 0.275)}px`;
  pill.style.paddingRight = `${Math.round(h * 0.375)}px`;
  pill.style.gap = `${Math.round(h * 0.2)}px`;
  pill.style.setProperty("--bg-opacity", String(opacity));

  const coverSize = Math.round(h * 0.5);
  cover.classList.toggle("hidden", !showIcon);
  cover.style.width = `${coverSize}px`;
  cover.style.height = `${coverSize}px`;
  cover.style.borderRadius = `${Math.max(3, Math.round(h * 0.175))}px`;

  const fontSize = Math.max(11, Math.min(Math.min(22, h - 8), Math.round((h * pct) / 100)));
  text.style.fontSize = `${fontSize}px`;
  text.style.fontFamily = fontFamily ? `"${fontFamily}", var(--font-ui)` : "var(--font-ui)";

  const themeKey = isGlass ? "glass" : "ceramic";
  const textKey = settings ? settings[`taskbar_${themeKey}_text`] : "orig";
  const customHex = settings ? settings[`taskbar_${themeKey}_text_custom`] : "";
  const preset = (TASKBAR_TEXT_PRESETS[themeKey] || []).find((p) => p.value === textKey);
  const resolvedHex = textKey === "custom" && customHex ? customHex : preset ? preset.hex : (isGlass ? "#F7FAFF" : "#494C50");
  text.style.color = resolvedHex;
}

function collectTaskbar() {
  const style = readSegment("taskbar_style") || "glass";
  const texture = readSegment("taskbar_texture") || "flat";
  return {
    taskbar_lyrics: $("taskbar_lyrics").checked,
    taskbar_show_icon: $("taskbar_show_icon").checked,
    taskbar_text_center: $("taskbar_text_center").checked,
    taskbar_style: style,
    taskbar_valign: readSegment("taskbar_valign") || "center",
    taskbar_texture: texture,
    taskbar_pos: $("taskbar_pos").value,
    taskbar_custom_ratio: Number($("taskbar_custom_ratio").value) / 100,
    taskbar_width: syncTierLabel("taskbar_width"),
    taskbar_height: syncTierLabel("taskbar_height"),
    taskbar_font_pct: syncTierLabel("taskbar_font_pct"),
    taskbar_font_family: $("taskbar_font_family").value,
    taskbar_motion: readSegment("taskbar_motion") || "slide",
    taskbar_opacity: Number($("taskbar_opacity").value) || 1,
    taskbar_glass_base: baseFor("glass", texture),
    taskbar_glass_rec: (settings && settings.taskbar_glass_rec) || "sleek",
    taskbar_ceramic_base: baseFor("ceramic", texture),
    taskbar_ceramic_rec: (settings && settings.taskbar_ceramic_rec) || "text",
    taskbar_glass_text: settings.taskbar_glass_text || "orig",
    taskbar_ceramic_text: settings.taskbar_ceramic_text || "orig",
    taskbar_glass_text_custom: settings.taskbar_glass_text_custom || "",
    taskbar_ceramic_text_custom: settings.taskbar_ceramic_text_custom || "",
  };
}

function bindSettings(s) {
  applyListOrder($("lyricsSourceList"), s.lyrics_source_order);
  $("lyric_source").value = s.lyric_source || "recognize";
  $("sample_seconds").value = s.sample_seconds;
  $("sampleLabel").textContent = Number(s.sample_seconds).toFixed(1) + "s";
  const lyricsList = $("lyricsSourceList");
  const enabledLyrics = Array.isArray(s.lyrics_sources) ? s.lyrics_sources : [];
  for (const item of listItems(lyricsList)) {
    item.querySelector('input[data-role="enabled"]').checked = enabledLyrics.includes(item.dataset.key);
  }
  applyListOrder($("recognizeSourceList"), s.recognize_order);
  $("netease_recognize_enabled").checked = s.netease_recognize_enabled !== false;
  $("shazam_enabled").checked = s.shazam_enabled !== false;
  $("qq_recognize_enabled").checked = s.qq_recognize_enabled !== false;
  $("acrcloud_recognize_enabled").checked = s.acrcloud_recognize_enabled !== false;
  $("audd_recognize_enabled").checked = s.audd_recognize_enabled !== false;
  $("acr_host").value = s.acr_host || "";
  $("acr_access_key").value = s.acr_access_key || "";
  $("acr_access_secret").value = s.acr_access_secret || "";
  $("audd_token").value = s.audd_token || "";
  $("offset_ms").value = s.offset_ms;
  $("auto_recognize").checked = s.auto_recognize;
  $("switch_detect").checked = s.switch_detect;
  $("autostart").checked = s.autostart;
  $("hotkey").value = s.hotkey || "";
  bindDeskSettings(s);
  bindTaskbarSettings(s);
  syncCombos();
  syncRanges();
}

function collectDesk() {
  const colorChoice = $("desk_color").value;
  return {
    desk_lyrics: $("desk_lyrics").checked,
    desk_locked: $("desk_locked").checked,
    desk_style: $("desk_style").value,
    desk_color: colorChoice === "custom" ? $("desk_color_custom").dataset.hex || "#c96f4a" : colorChoice,
    desk_scale: Number($("desk_scale").value),
    desk_opacity: Number($("desk_opacity").value),
    desk_align: $("desk_align").value,
    desk_motion: $("desk_motion").value,
    desk_font: $("desk_font").value.trim(),
    desk_vertical: $("desk_vertical").checked,
    desk_trans: $("desk_trans").checked,
    desk_roman: $("desk_roman").checked,
    desk_next: $("desk_next").checked,
  };
}

let autoSaveTimer = null;
function scheduleAutoSave(delay = 180) {
  clearTimeout(autoSaveTimer);
  autoSaveTimer = setTimeout(() => {
    autoSaveTimer = null;
    save();
  }, delay);
}

async function patchDesk(values) {
  try {
    const st = await invoke("patch_desk_settings", { patch: values });
    settings = st.settings;
    bindDeskSettings(settings);
    bindTaskbarSettings(settings);
  } catch (err) {
    console.error("桌面歌词设置应用失败", err);
  }
}

let customPosTimer = null;

function patchCustomRatio() {
  if (customPosTimer) {
    clearTimeout(customPosTimer);
    customPosTimer = null;
  }
  patchDesk({ taskbar_pos: "custom", taskbar_custom_ratio: Number($("taskbar_custom_ratio").value) / 100 });
}

function scheduleCustomRatio() {
  if (customPosTimer) return;
  customPosTimer = setTimeout(() => {
    customPosTimer = null;
    patchDesk({ taskbar_pos: "custom", taskbar_custom_ratio: Number($("taskbar_custom_ratio").value) / 100 });
  }, 80);
}

function onTaskbarChange(event) {
  const el = event.target;
  if (!el) return;
  if (el.type === "radio") {
    if (el.name === "taskbar_style") {
      const texture = readSegment("taskbar_texture") || "flat";
      const patch = { taskbar_style: el.value };
      if (el.value === "glass") patch.taskbar_glass_base = baseFor("glass", texture);
      else patch.taskbar_ceramic_base = baseFor("ceramic", texture);
      patchDesk(patch);
      return;
    }
    if (el.name === "taskbar_texture") {
      const style = readSegment("taskbar_style") || "glass";
      const patch = { taskbar_texture: el.value };
      if (style === "glass") patch.taskbar_glass_base = baseFor(style, el.value);
      else patch.taskbar_ceramic_base = baseFor(style, el.value);
      patchDesk(patch);
      return;
    }
    patchDesk({ [el.name]: el.value });
    return;
  }
  if (!el.id) return;
  if (el.type === "checkbox") {
    patchDesk({ [el.id]: el.checked });
    return;
  }
  if (el.id === "taskbar_pos") {
    syncTaskbarCustomRow();
    patchDesk({ taskbar_pos: el.value });
    return;
  }
  if (el.id === "taskbar_custom_ratio") {
    $("taskbarCustomLabel").textContent = `${Math.round(Number(el.value))}%`;
    patchCustomRatio();
    return;
  }
  if (TASKBAR_TIER_SLIDERS[el.id]) {
    patchDesk({ [el.id]: syncTierLabel(el.id) });
    return;
  }
  if (el.id === "taskbar_opacity") {
    $("taskbarOpacityLabel").textContent = `${Math.round(Number(el.value) * 100)}%`;
    patchDesk({ taskbar_opacity: Number(el.value) });
    return;
  }
  if (el.id === "offset_ms") {
    patchDesk({ offset_ms: Math.round(Number(el.value) || 0) });
    return;
  }
  patchDesk({ [el.id]: el.value });
}

function onDeskChange(event) {
  const el = event.target;
  if (!el || !el.id) return;
  if (el.id === "desk_color") {
    const custom = el.value === "custom";
    $("deskCustomRow").classList.toggle("hidden", !custom);
    patchDesk({ desk_color: custom ? $("desk_color_custom").dataset.hex || "#c96f4a" : el.value });
    return;
  }
  if (el.id === "desk_scale") {
    $("deskScaleLabel").textContent = Math.round(Number(el.value) * 100) + "%";
    patchDesk({ desk_scale: Number(el.value) });
    return;
  }
  if (el.id === "desk_opacity") {
    $("deskOpacityLabel").textContent = Math.round(Number(el.value) * 100) + "%";
    patchDesk({ desk_opacity: Number(el.value) });
    return;
  }
  if (el.type === "checkbox") {
    patchDesk({ [el.id]: el.checked });
    return;
  }
  if (el.id === "desk_font") {
    patchDesk({ desk_font: el.value.trim() });
    return;
  }
  patchDesk({ [el.id]: el.value });
}

function renderUpdateInfo(info) {
  updateInfo = info;
  const badge = $("aboutBadge");
  const arrow = $("aboutUpdateArrow");
  if (!badge || !arrow) return;
  if (info?.has_update) {
    arrow.classList.remove("hidden");
    badge.classList.add("update-available");
    badge.title = `发现新版本 v${info.latest_version}，点击查看`;
    badge.setAttribute("role", "button");
    badge.setAttribute("tabindex", "0");
  } else {
    arrow.classList.add("hidden");
    badge.classList.remove("update-available");
    badge.removeAttribute("role");
    badge.removeAttribute("tabindex");
    badge.title = "已是最新版本";
  }
}

async function checkForUpdate() {
  updateCheckedAt = Date.now();
  try {
    const info = await invoke("check_update");
    renderUpdateInfo(info);
  } catch (err) {
    console.warn("检查更新失败", err);
    if (!updateInfo?.has_update) {
      const badge = $("aboutBadge");
      if (badge) badge.title = "检查更新失败";
    }
  }
}

async function syncAppVersion() {
  try {
    const version = await invoke("get_app_version");
    const node = $("aboutVersion");
    if (node && version) node.textContent = `v${version}`;
  } catch (_) {}
}

function showTab(name) {
  closeOpenCombo(false);
  const mainEl = document.querySelector("main");
  const previous = document.querySelector(".tab-btn.active");
  const changed = !previous || previous.dataset.tab !== name;
  document.querySelectorAll(".tab-btn").forEach((btn) => {
    const active = btn.dataset.tab === name;
    btn.classList.toggle("active", active);
    btn.setAttribute("aria-selected", active ? "true" : "false");
  });
  document.querySelectorAll("[data-panel]").forEach((panel) => {
    panel.classList.toggle("hidden", panel.dataset.panel !== name);
  });
  if (changed && mainEl) mainEl.scrollTop = 0;
  if (name === "general" && Date.now() - updateCheckedAt > 30 * 60 * 1000) checkForUpdate();
}

function showDisplaySub(name) {
  closeOpenCombo(false);
  document.querySelectorAll("#displaySubtabs .subtab").forEach((btn) => {
    const active = btn.dataset.subtab === name;
    btn.classList.toggle("active", active);
    btn.setAttribute("aria-selected", active ? "true" : "false");
  });
  document.querySelectorAll("[data-subpanel]").forEach((panel) => {
    panel.classList.toggle("hidden", panel.dataset.subpanel !== name);
  });
}

function focusCard(id) {
  const card = $(id);
  if (!card) return;
  const panel = card.closest("[data-panel]");
  if (panel) showTab(panel.dataset.panel);
  const sub = card.closest("[data-subpanel]");
  if (sub) showDisplaySub(sub.dataset.subpanel);
  requestAnimationFrame(() => {
    card.scrollIntoView({ behavior: "smooth", block: "start" });
  });
}

function focusDeskCard() {
  focusCard("deskCard");
}

function collectSettings() {
  const next = { ...settings };
  next.lyric_source = $("lyric_source").value;
  next.device = $("device").value;
  next.sample_seconds = Number($("sample_seconds").value);
  const lyricsList = $("lyricsSourceList");
  next.lyrics_source_order = listOrder(lyricsList);
  next.lyrics_sources = listItems(lyricsList)
    .filter((item) => item.querySelector('input[data-role="enabled"]').checked)
    .map((item) => item.dataset.key);
  next.recognize_order = listOrder($("recognizeSourceList"));
  next.netease_recognize_enabled = $("netease_recognize_enabled").checked;
  next.shazam_enabled = $("shazam_enabled").checked;
  next.qq_recognize_enabled = $("qq_recognize_enabled").checked;
  next.acrcloud_recognize_enabled = $("acrcloud_recognize_enabled").checked;
  next.audd_recognize_enabled = $("audd_recognize_enabled").checked;
  next.acr_host = $("acr_host").value.trim();
  next.acr_access_key = $("acr_access_key").value.trim();
  next.acr_access_secret = $("acr_access_secret").value.trim();
  next.audd_token = $("audd_token").value.trim();
  next.offset_ms = Number($("offset_ms").value) || 0;
  next.auto_recognize = $("auto_recognize").checked;
  next.switch_detect = $("switch_detect").checked;
  next.autostart = $("autostart").checked;
  next.hotkey = $("hotkey").value.trim();
  Object.assign(next, collectDesk(), collectTaskbar());
  return next;
}

async function refreshStatus() {
  try {
    const st = await invoke("get_status");
    const pill = $("statusPill");
    if (st.capturing) {
      pill.className = "pill pill-ok";
      pill.textContent = "采集中";
    } else {
      pill.className = "pill pill-err";
      pill.textContent = "未采集";
    }
    const errBox = $("captureError");
    if (st.error) {
      errBox.textContent = st.error;
      errBox.classList.remove("hidden");
    } else {
      errBox.classList.add("hidden");
    }
  } catch (err) {
    $("captureError").textContent = "状态获取失败：" + err;
    $("captureError").classList.remove("hidden");
  }
  syncLastOutcome();
}

function renderOutcome(outcome) {
  lastOutcome = outcome;
  lastOutcomeSig = outcomeSignature(outcome);
  const msgBox = $("resultMessage");
  if (outcome.message) {
    msgBox.textContent = outcome.message;
    msgBox.classList.remove("hidden");
  } else {
    msgBox.classList.add("hidden");
  }
  const body = $("resultBody");
  const empty = $("resultEmpty");
  if (!outcome.matched) {
    body.classList.add("hidden");
    empty.classList.remove("hidden");
    $("lyricMeta").textContent = "";
    return;
  }
  const m = outcome.matched;
  empty.classList.add("hidden");
  body.classList.remove("hidden");
  $("trackTitle").textContent = m.title || "未知歌曲";
  $("trackArtist").textContent = m.artist || "";
  $("trackAlbum").textContent = [m.album, m.provider].filter(Boolean).join(" · ");
  const cover = $("cover");
  if (m.cover_url) {
    cover.src = m.cover_url;
    cover.classList.remove("hidden");
  } else {
    cover.classList.add("hidden");
  }

  const preview = $("lyricPreview");
  const lyric = outcome.lyrics;
  if (!lyric || !lyric.lines || !lyric.lines.length) {
    const title = escapeHtml(m.title || "未知歌曲");
    const artist = escapeHtml(m.artist || "");
    preview.innerHTML = `<div class="lyric-line focus">${title}</div>${artist ? `<div class="lyric-line">${artist}</div>` : ""}`;
    $("lyricMeta").textContent = "纯音乐 / 暂无歌词";
    return;
  }
  const offset = Number(intOffsetMs());
  const pos = (m.play_offset_ms || 0) + offset;
  let focus = lyric.lines.findIndex((l) => l.time_ms > pos);
  focus = focus === -1 ? lyric.lines.length - 1 : focus - 1;
  const start = Math.max(0, focus - 1);
  const slice = lyric.lines.slice(start, start + 4);
  preview.innerHTML = slice
    .map((line, i) => {
      const cls = start + i === focus ? "lyric-line focus" : "lyric-line";
      const trans = line.trans ? `<span class="trans">${escapeHtml(line.trans)}</span>` : "";
      return `<div class="${cls}">${escapeHtml(line.text)}${trans}</div>`;
    })
    .join("");
  $("lyricMeta").textContent = `歌词来源：${lyric.source}`;
}

function intOffsetMs() {
  return settings ? Number(settings.offset_ms) || 0 : 0;
}

async function recognize() {
  const btn = $("recognizeBtn");
  btn.disabled = true;
  btn.textContent = "识别中…";
  try {
    const outcome = await invoke("recognize_now");
    renderOutcome(outcome);
  } catch (err) {
    renderOutcome({ matched: null, lyrics: null, sample_seconds: 0, elapsed_ms: 0, message: "识别失败：" + err });
  } finally {
    btn.disabled = false;
    btn.textContent = "立即识别";
    refreshStatus();
  }
}

async function save() {
  try {
    settings = await invoke("save_settings", { settings: collectSettings() });
    bindSettings(settings);
    refreshStatus();
  } catch (err) {
    console.error("保存失败", err);
  }
}

function bindTabKeys() {
  const tabs = $("displaySubtabs");
  const panels = document.querySelector(".tabs");
  if (panels) {
    panels.addEventListener("keydown", (event) => {
      const keys = ["ArrowDown", "ArrowUp", "Home", "End"];
      if (!keys.includes(event.key)) return;
      const buttons = [...panels.querySelectorAll(".tab-btn")];
      const current = buttons.findIndex((btn) => btn.classList.contains("active"));
      let next = current;
      if (event.key === "ArrowDown") next = (current + 1) % buttons.length;
      else if (event.key === "ArrowUp") next = (current - 1 + buttons.length) % buttons.length;
      else if (event.key === "Home") next = 0;
      else next = buttons.length - 1;
      event.preventDefault();
      showTab(buttons[next].dataset.tab);
      buttons[next].focus();
    });
  }
  if (tabs) {
    tabs.addEventListener("keydown", (event) => {
      const keys = ["ArrowLeft", "ArrowRight", "Home", "End"];
      if (!keys.includes(event.key)) return;
      const buttons = [...tabs.querySelectorAll(".subtab")];
      const current = buttons.findIndex((btn) => btn.classList.contains("active"));
      let next = current;
      if (event.key === "ArrowRight") next = (current + 1) % buttons.length;
      else if (event.key === "ArrowLeft") next = (current - 1 + buttons.length) % buttons.length;
      else if (event.key === "Home") next = 0;
      else next = buttons.length - 1;
      event.preventDefault();
      showDisplaySub(buttons[next].dataset.subtab);
      buttons[next].focus();
    });
  }
}

async function init() {
  settings = await invoke("get_settings");
  await loadDevices();
  initFontSelects();
  initCombos();
  buildTextSwatches();
  makeSortable($("lyricsSourceList"));
  makeSortable($("recognizeSourceList"));
  bindSettings(settings);
  syncCombos();
  syncRanges();
  syncAppVersion();
  checkForUpdate();

  document.querySelectorAll(".tab-btn").forEach((btn) => {
    btn.addEventListener("click", () => showTab(btn.dataset.tab));
  });
  document.querySelectorAll("#displaySubtabs .subtab").forEach((btn) => {
    btn.addEventListener("click", () => showDisplaySub(btn.dataset.subtab));
  });
  bindTabKeys();

  document.addEventListener("input", (event) => {
    const el = event.target;
    if (el instanceof HTMLInputElement && el.type === "range") updateRangeFill(el);
  });

  $("sample_seconds").addEventListener("input", () => {
    $("sampleLabel").textContent = Number($("sample_seconds").value).toFixed(1) + "s";
  });
  $("sample_seconds").addEventListener("change", () => scheduleAutoSave(0));
  $("refreshDevices").addEventListener("click", loadDevices);
  $("recognizeBtn").addEventListener("click", recognize);
  $("retryBtn").addEventListener("click", async () => {
    try {
      settings = await invoke("save_settings", { settings: collectSettings() });
      const st = await invoke("retry_capture");
      if (st.error) {
        $("captureError").textContent = st.error;
        $("captureError").classList.remove("hidden");
      }
    } catch (err) {
      $("captureError").textContent = "重试失败：" + err;
      $("captureError").classList.remove("hidden");
    }
    refreshStatus();
  });
  for (const id of ["device", "auto_recognize", "switch_detect", "autostart"]) {
    $(id).addEventListener("change", () => scheduleAutoSave(0));
  }
  for (const listId of ["lyricsSourceList", "recognizeSourceList"]) {
    $(listId).addEventListener("change", () => scheduleAutoSave(0));
  }
  for (const id of ["acr_host", "acr_access_key", "acr_access_secret", "audd_token"]) {
    $(id).addEventListener("input", () => scheduleAutoSave(480));
    $(id).addEventListener("change", () => scheduleAutoSave(0));
  }
  $("previewStageDark").addEventListener("click", () => {
    $("previewStage").classList.add("stage-dark");
    $("previewStage").classList.remove("stage-light");
    $("previewStageDark").classList.add("active");
    $("previewStageLight").classList.remove("active");
  });
  $("previewStageLight").addEventListener("click", () => {
    $("previewStage").classList.add("stage-light");
    $("previewStage").classList.remove("stage-dark");
    $("previewStageLight").classList.add("active");
    $("previewStageDark").classList.remove("active");
  });
  $("lyric_source").addEventListener("change", () => {
    patchDesk({ lyric_source: $("lyric_source").value });
  });
  $("deskCard").addEventListener("change", onDeskChange);
  $("taskbarCard").addEventListener("change", onTaskbarChange);

  $("hotkey").addEventListener("click", startHotkeyCapture);
  $("hotkey").addEventListener("blur", () => {
    if (hotkeyCapturing) stopHotkeyCapture(true);
  });
  document.addEventListener("keydown", onHotkeyKeydown, true);
  $("hotkeyClear").addEventListener("click", clearHotkey);

  $("desk_color_custom").addEventListener("click", openDeskColorPicker);
  $("cpOk").addEventListener("click", confirmColorPicker);
  $("cpCancel").addEventListener("click", closeColorPicker);
  $("cpHue").addEventListener("input", pickerSyncFromSliders);
  $("cpSat").addEventListener("input", pickerSyncFromSliders);
  $("cpLight").addEventListener("input", pickerSyncFromSliders);
  $("cpHex").addEventListener("input", pickerSyncFromHex);
  $("colorPickerBackdrop").addEventListener("mousedown", (e) => {
    if (e.target === $("colorPickerBackdrop")) closeColorPicker();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !$("colorPickerBackdrop").classList.contains("hidden")) closeColorPicker();
  });
  $("taskbar_opacity").addEventListener("input", () => {
    $("taskbarOpacityLabel").textContent = `${Math.round(Number($("taskbar_opacity").value) * 100)}%`;
    syncTaskbarPreview();
  });
  for (const id of Object.keys(TASKBAR_TIER_SLIDERS)) {
    $(id).addEventListener("input", () => {
      syncTierLabel(id);
      syncTaskbarPreview();
    });
  }
  $("taskbar_custom_ratio").addEventListener("input", () => {
    $("taskbarCustomLabel").textContent = `${Math.round(Number($("taskbar_custom_ratio").value))}%`;
    scheduleCustomRatio();
  });
  $("desk_scale").addEventListener("input", () => {
    $("deskScaleLabel").textContent = Math.round(Number($("desk_scale").value) * 100) + "%";
  });
  $("desk_opacity").addEventListener("input", () => {
    $("deskOpacityLabel").textContent = Math.round(Number($("desk_opacity").value) * 100) + "%";
  });
  $("resetDeskPos").addEventListener("click", async () => {
    try {
      await invoke("reset_desk_position");
    } catch (err) {
      console.error("重置桌面歌词位置失败", err);
    }
  });
  $("aboutGithub").addEventListener("click", async () => {
    try {
      await invoke("open_github");
    } catch (err) {
      console.error("打开 GitHub 失败", err);
    }
  });
  $("aboutBadge").addEventListener("click", async () => {
    if (!updateInfo?.has_update) return;
    try {
      await invoke("open_url", { url: updateInfo.release_url });
    } catch (err) {
      console.error("打开新版本页面失败", err);
    }
  });
  $("aboutBadge").addEventListener("keydown", (event) => {
    if (event.key !== "Enter" && event.key !== " ") return;
    if (!updateInfo?.has_update) return;
    event.preventDefault();
    $("aboutBadge").click();
  });

  listen("recognize-done", (event) => renderOutcome(event.payload));
  listen("recognize-retry", (event) => {
    const info = event.payload || {};
    const msgBox = $("resultMessage");
    msgBox.textContent = `尚未识别到歌曲，${info.wait_secs ?? 1} 秒后自动重试（第 ${info.attempt ?? 1} 次）…`;
    msgBox.classList.remove("hidden");
  });
  listen("settings-changed", (event) => {
    if (!event.payload) return;
    settings = event.payload;
    bindDeskSettings(settings);
    bindTaskbarSettings(settings);
    $("lyric_source").value = settings.lyric_source || "recognize";
    syncCombos();
    syncRanges();
  });
  listen("open-settings-section", (event) => {
    if (event.payload === "desk") focusDeskCard();
    else if (event.payload === "taskbar") focusCard("taskbarCard");
  });

  refreshStatus();
  setInterval(refreshStatus, 2000);
}

window.addEventListener("DOMContentLoaded", init);