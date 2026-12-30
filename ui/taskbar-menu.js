const tauri = window.__TAURI__;
const invoke = tauri.core.invoke;
const listen = tauri.event.listen;

const shell = document.getElementById("shell");
const root = document.getElementById("menu");
const submenu = document.getElementById("submenu");

const sourceItems = [
  { id: "taskbar_source_recognize", label: "听歌识曲", match: "recognize" },
  { id: "taskbar_source_media", label: "外部播放器", match: "media" },
  { id: "taskbar_source_auto", label: "自动", match: "auto" },
];

const positionItems = [
  { id: "taskbar_pos_left", label: "靠左", match: "left" },
  { id: "taskbar_pos_center", label: "居中", match: "center" },
  { id: "taskbar_pos_before_icons", label: "图标区左侧", match: "before_icons" },
  { id: "taskbar_pos_after_icons", label: "图标区右侧", match: "after_icons" },
  { id: "taskbar_pos_right", label: "靠右", match: "right" },
];

let currentSettings = null;
let submenuKind = null;
let submenuAnchor = null;
let closeSubTimer = null;
let focusIndex = -1;

function sourceLabel(src) {
  const found = sourceItems.find((item) => item.match === src);
  return found ? found.label : "听歌识曲";
}

function positionLabel(pos) {
  const found = positionItems.find((item) => item.match === pos);
  if (found) return found.label;
  return pos === "custom" ? "自定义" : "选择";
}

function applyTheme(settings) {
  const isGlass = (settings && settings.taskbar_style) === "glass";
  document.body.classList.toggle("theme-glass", isGlass);
  document.body.classList.toggle("theme-ceramic", !isGlass);
}

function resizeToContent() {
  requestAnimationFrame(async () => {
    const height = Math.ceil(shell.getBoundingClientRect().height);
    if (height > 0) {
      try {
        await invoke("taskbar_menu_resize", { height });
      } catch (err) {
        console.error(err);
      }
    }
  });
}

function addSeparator(container) {
  const sep = document.createElement("div");
  sep.className = "sep";
  sep.setAttribute("role", "separator");
  container.appendChild(sep);
}

function cancelSubmenuClose() {
  if (closeSubTimer) {
    clearTimeout(closeSubTimer);
    closeSubTimer = null;
  }
}

function scheduleSubmenuClose() {
  cancelSubmenuClose();
  if (!submenuKind) return;
  closeSubTimer = setTimeout(() => {
    closeSubTimer = null;
    closeSubmenu();
  }, 160);
}

function addThemeSegment(container, settings) {
  const wrap = document.createElement("div");
  wrap.className = "seg-wrap";
  const seg = document.createElement("div");
  seg.className = "menu-seg";
  const style = settings.taskbar_style || "glass";

  const choices = [
    { id: "taskbar_style_glass", value: "glass", label: "黑玻璃" },
    { id: "taskbar_style_ceramic", value: "ceramic", label: "白瓷" },
  ];
  for (const choice of choices) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "menu-seg-btn" + (style === choice.value ? " active" : "");
    btn.textContent = choice.label;
    btn.addEventListener("mouseenter", scheduleSubmenuClose);
    btn.addEventListener("click", (event) => {
      event.stopPropagation();
      runAction(choice.id);
    });
    seg.appendChild(btn);
  }
  wrap.appendChild(seg);
  container.appendChild(wrap);
}

function addRow(container, { label, hint, toggle, checked, radio, value, submenu: hasSubmenu, primary, danger, onClick, onHover }) {
  const row = document.createElement("div");
  const classes = ["item"];
  if (hasSubmenu) classes.push("submenu-item");
  if (primary) classes.push("primary");
  if (danger) classes.push("danger");
  row.className = classes.join(" ");
  row.setAttribute("role", "menuitem");
  row.tabIndex = -1;

  const text = document.createElement("span");
  text.className = "label";
  text.textContent = label;
  row.appendChild(text);

  const trailing = document.createElement("span");
  trailing.className = "trailing";
  if (hint) {
    const h = document.createElement("span");
    h.className = "hint";
    h.textContent = hint;
    trailing.appendChild(h);
  }
  if (value) {
    const val = document.createElement("span");
    val.className = "value";
    val.textContent = value;
    trailing.appendChild(val);
  }
  if (hasSubmenu) {
    const arrow = document.createElement("span");
    arrow.className = "arrow";
    arrow.textContent = "›";
    trailing.appendChild(arrow);
  } else if (toggle) {
    const dot = document.createElement("span");
    dot.className = "dot" + (checked ? " on" : "");
    trailing.appendChild(dot);
  } else if (radio) {
    const mark = document.createElement("span");
    mark.className = "radio-dot" + (checked ? " on" : "");
    mark.textContent = "●";
    trailing.appendChild(mark);
  }
  if (trailing.childNodes.length) row.appendChild(trailing);

  row.addEventListener("click", (event) => {
    event.stopPropagation();
    onClick();
  });
  if (onHover) row.addEventListener("mouseenter", onHover);
  container.appendChild(row);
  return row;
}

function resetSubmenuLocal() {
  cancelSubmenuClose();
  submenuKind = null;
  submenuAnchor = null;
  submenu.textContent = "";
  submenu.classList.add("hidden");
  submenu.style.marginTop = "0px";
  shell.classList.remove("side-left", "side-right");
}

async function closeSubmenu() {
  cancelSubmenuClose();
  if (!submenuKind) return;
  resetSubmenuLocal();
  try {
    await invoke("taskbar_menu_flyout", { open: false });
  } catch (err) {
    console.error(err);
  }
}

async function openSubmenu(kind, anchorRow, items, activeValue) {
  cancelSubmenuClose();
  if (submenuKind === kind) return;
  const wasOpen = !!submenuKind;
  submenuKind = kind;
  submenuAnchor = anchorRow;
  submenu.textContent = "";
  items.forEach((item) => {
    addRow(submenu, {
      label: item.label,
      radio: true,
      checked: activeValue === item.match,
      onClick: () => runAction(item.id),
    });
  });
  submenu.classList.remove("hidden");
  requestAnimationFrame(async () => {
    if (submenuKind !== kind) return;
    if (submenuAnchor) {
      const mainHeight = root.getBoundingClientRect().height;
      const subHeight = submenu.getBoundingClientRect().height;
      const top = Math.max(0, Math.min(submenuAnchor.offsetTop, Math.max(0, mainHeight - subHeight)));
      submenu.style.marginTop = `${top}px`;
    }
    if (!wasOpen) {
      try {
        const side = await invoke("taskbar_menu_flyout", { open: true });
        if (submenuKind !== kind) return;
        shell.classList.toggle("side-left", side === "left");
        shell.classList.toggle("side-right", side === "right");
      } catch (err) {
        console.error(err);
      }
    }
  });
}

function runAction(id) {
  return invoke("taskbar_menu_action", { id }).catch((err) => console.error(err));
}

function renderMain() {
  resetSubmenuLocal();
  focusIndex = -1;
  root.textContent = "";
  const settings = currentSettings || {};
  applyTheme(settings);

  const isMedia = settings.lyric_source === "media";
  addRow(root, {
    label: isMedia ? "播放 / 暂停" : "立即识别",
    hint: isMedia ? "" : (settings.hotkey || ""),
    primary: true,
    onHover: scheduleSubmenuClose,
    onClick: () => runAction(isMedia ? "taskbar_toggle_playback" : "taskbar_recognize"),
  });

  addSeparator(root);
  addThemeSegment(root, settings);
  addSeparator(root);

  const sourceRow = addRow(root, {
    label: "来源",
    value: sourceLabel(settings.lyric_source || "recognize"),
    submenu: true,
    onClick: () => openSubmenu("source", sourceRow, sourceItems, settings.lyric_source || "recognize"),
    onHover: () => openSubmenu("source", sourceRow, sourceItems, settings.lyric_source || "recognize"),
  });
  sourceRow._openSub = () => openSubmenu("source", sourceRow, sourceItems, settings.lyric_source || "recognize");

  addRow(root, {
    label: "显示封面图标",
    toggle: true,
    checked: settings.taskbar_show_icon !== false,
    onHover: scheduleSubmenuClose,
    onClick: () => runAction("taskbar_icon_toggle"),
  });
  addRow(root, {
    label: "显示桌面歌词",
    toggle: true,
    checked: !!settings.desk_lyrics,
    onHover: scheduleSubmenuClose,
    onClick: () => runAction("taskbar_desk_toggle"),
  });
  const positionRow = addRow(root, {
    label: "位置",
    value: positionLabel(settings.taskbar_pos),
    submenu: true,
    onClick: () => openSubmenu("position", positionRow, positionItems, settings.taskbar_pos),
    onHover: () => openSubmenu("position", positionRow, positionItems, settings.taskbar_pos),
  });
  positionRow._openSub = () => openSubmenu("position", positionRow, positionItems, settings.taskbar_pos);

  addSeparator(root);

  addRow(root, {
    label: "外观设置…",
    onHover: scheduleSubmenuClose,
    onClick: () => runAction("taskbar_settings"),
  });
  addRow(root, {
    label: "退出应用",
    danger: true,
    onHover: scheduleSubmenuClose,
    onClick: () => runAction("taskbar_quit"),
  });

  resizeToContent();
}

function focusableRows(container) {
  return [...container.querySelectorAll(".item")];
}

function moveFocus(container, delta) {
  const rows = focusableRows(container);
  if (!rows.length) return;
  rows.forEach((r) => r.classList.remove("focused"));
  focusIndex = focusIndex < 0 ? (delta > 0 ? 0 : rows.length - 1) : (focusIndex + delta + rows.length) % rows.length;
  rows[focusIndex].classList.add("focused");
  rows[focusIndex].focus();
}

submenu.addEventListener("mouseenter", cancelSubmenuClose);

async function refresh(settings) {
  try {
    currentSettings = settings || (await invoke("get_settings"));
    renderMain();
  } catch (err) {
    console.error(err);
  }
}

listen("menu-refresh", (event) => refresh(event.payload));
document.addEventListener("keydown", (event) => {
  const activeContainer = submenuKind ? submenu : root;
  if (event.key === "Escape") {
    if (submenuKind) {
      closeSubmenu();
      focusIndex = -1;
    } else {
      invoke("taskbar_menu_close").catch(() => {});
    }
    return;
  }
  if (event.key === "ArrowDown") {
    event.preventDefault();
    moveFocus(activeContainer, 1);
  } else if (event.key === "ArrowUp") {
    event.preventDefault();
    moveFocus(activeContainer, -1);
  } else if (event.key === "ArrowRight" && !submenuKind) {
    const rows = focusableRows(root);
    const cur = rows[focusIndex];
    if (cur && typeof cur._openSub === "function") {
      event.preventDefault();
      cur._openSub().then(() => {
        focusIndex = -1;
        moveFocus(submenu, 1);
      });
    }
  } else if (event.key === "ArrowLeft" && submenuKind) {
    event.preventDefault();
    closeSubmenu();
    focusIndex = -1;
  } else if (event.key === "Enter") {
    const rows = focusableRows(activeContainer);
    if (rows[focusIndex]) {
      event.preventDefault();
      rows[focusIndex].click();
    }
  }
});
document.addEventListener("contextmenu", (event) => event.preventDefault());
refresh();
