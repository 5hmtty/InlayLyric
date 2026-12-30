//! 底部任务栏歌词条：窗口定位与任务栏空闲区测量。

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, HWINEVENTHOOK, IUIAutomation, SetWinEventHook, UnhookWinEvent, WINEVENTPROC,
    UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_GroupControlTypeId,
    UIA_HyperlinkControlTypeId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId, UIA_PaneControlTypeId,
    UIA_ProgressBarControlTypeId, UIA_SliderControlTypeId, UIA_SplitButtonControlTypeId, UIA_TabItemControlTypeId,
    UIA_TextControlTypeId,
    TreeScope_Descendants,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowExW, FindWindowW, GetAncestor, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetGUIThreadInfo, GetMessageW, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, GUITHREADINFO, IsIconic, IsWindow,
    IsWindowVisible, MSG, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    GA_ROOT, GWLP_HWNDPARENT, GWL_EXSTYLE, GW_CHILD, GW_HWNDNEXT, GW_HWNDPREV, GW_OWNER, EVENT_OBJECT_REORDER,
    EVENT_SYSTEM_FOREGROUND, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, GUI_INMENUMODE, GUI_POPUPMENUMODE,
    GUI_SYSTEMMENUMODE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

use super::desk;
use super::state::AppState;

const WIDTH_MIN: f64 = 160.0;
const WIDTH_MAX: f64 = 700.0;
const HEIGHT_MIN: f64 = 24.0;
const HEIGHT_MAX: f64 = 40.0;
const SIDE_MARGIN: f64 = 8.0;
const ICON_GAP: f64 = 6.0;
/// 胶囊上下各留的余量（DIP），避免贴满任务栏边缘。
const HEIGHT_MARGIN: f64 = 2.0;
/// 任务栏薄于此厚度（DIP）时放不下最小胶囊，直接隐藏。
const MIN_TASKBAR_THICKNESS: f64 = 30.0;
/// Windows 11 任务栏窗口顶部自带的可见边框（DIP），不计入可见面板。
const TASKBAR_TOP_BORDER: f64 = 1.0;
/// 透明窗四周留白（DIP），供胶囊外侧嵌槽阴影与受光唇口显示；与 taskbar.css 的 --pill-pad-* 保持一致。
const PAD_X_DIP: f64 = 3.0;
const PAD_TOP_DIP: f64 = 2.0;
const PAD_BOTTOM_DIP: f64 = 4.0;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Geom {
    hwnd: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

static LAST_GEOM: Mutex<Option<Geom>> = Mutex::new(None);
static BAR_SIG: Mutex<Option<(isize, i32, i32, u32)>> = Mutex::new(None);
static FULLSCREEN_SINCE: Mutex<Option<Instant>> = Mutex::new(None);
static LYRIC_HWND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_HWND: AtomicIsize = AtomicIsize::new(0);
static RECREATING: AtomicBool = AtomicBool::new(false);
static LAST_ICON_SYNC: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_APPS: Mutex<Option<((i32, i32), Instant)>> = Mutex::new(None);
static LAST_APPS_Y: Mutex<Option<(i32, Instant)>> = Mutex::new(None);
#[derive(Clone, PartialEq)]
struct IconLayout {
    apps: Option<(i32, i32)>,
    gaps: Vec<(i32, i32)>,
}

struct IconFilter {
    key: (isize, i32, i32, i32, i32),
    accepted: IconLayout,
    last: IconLayout,
}

static ICON_FILTER: Mutex<Option<IconFilter>> = Mutex::new(None);
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
static OWNER_LINK: Mutex<Option<(isize, isize)>> = Mutex::new(None);
static OWNER_RETRY_AFTER: Mutex<Option<Instant>> = Mutex::new(None);
static HOOK_ONCE: Once = Once::new();
const MENU_PAD_X: f64 = 12.0;
const MENU_WIDTH: f64 = 232.0 + MENU_PAD_X * 2.0;
const SUBMENU_WIDTH: f64 = 160.0;
const MENU_GAP: f64 = 6.0;
const MENU_HEIGHT: f64 = 320.0;
static MENU_FLYOUT: AtomicU8 = AtomicU8::new(0);
/// 切前台时系统会短暂把任务栏/切换器当作铺满屏幕的前台窗口；持续一段时间才认定是真全屏。
const FULLSCREEN_GRACE: Duration = Duration::from_millis(260);
/// 图标区左侧/右侧位置需要跟随任务栏应用开关，定期重新测量 UIA 应用区范围。
const ICON_FOLLOW_INTERVAL: Duration = Duration::from_millis(200);

struct TaskbarMetrics {
    hwnd: isize,
    bar: RECT,
    scale: f64,
    apps: Option<(i32, i32)>,
    apps_center_y: Option<i32>,
    gaps: Vec<(i32, i32)>,
}

fn metrics_sig(metrics: &TaskbarMetrics) -> (isize, i32, i32, u32) {
    (
        metrics.hwnd,
        metrics.bar.right - metrics.bar.left,
        metrics.bar.bottom - metrics.bar.top,
        (metrics.scale * 96.0).round() as u32,
    )
}

/// 根据设置显示或隐藏任务栏歌词条并立即重排。
pub fn apply_window(app: &AppHandle) {
    let state = app.state::<AppState>();
    let settings = state.settings_snapshot();
    if !settings.taskbar_lyrics {
        LYRIC_HWND.store(0, Ordering::Relaxed);
        if let Some(window) = app.get_webview_window("taskbar") {
            if let Some(hwnd) = raw_hwnd(&window) {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            let _ = window.hide();
        }
        if let Ok(mut last) = LAST_GEOM.lock() {
            *last = None;
        }
        if let Ok(mut sig) = BAR_SIG.lock() {
            *sig = None;
        }
        return;
    }
    let Some(window) = ensure_taskbar_window(app) else {
        return;
    };
    tune_window(&window);
    install_zorder_hook();
    if let Err(e) = place_window(app, &window, true) {
        eprintln!("taskbar position failed: {e}");
        return;
    }
    if foreground_is_fullscreen() {
        if let Some(hwnd) = raw_hwnd(&window) {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

/// 定时跟随任务栏布局变化，并维持歌词条始终压在任务栏上层。
pub fn refresh(app: &AppHandle) {
    let state = app.state::<AppState>();
    let settings = state.settings_snapshot();
    if !settings.taskbar_lyrics {
        LYRIC_HWND.store(0, Ordering::Relaxed);
        if let Ok(mut since) = FULLSCREEN_SINCE.lock() {
            *since = None;
        }
        if let Some(window) = app.get_webview_window("taskbar") {
            if let Some(hwnd) = raw_hwnd(&window) {
                if unsafe { IsWindow(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() } {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    let _ = window.hide();
                    if let Ok(mut last) = LAST_GEOM.lock() {
                        *last = None;
                    }
                    if let Ok(mut sig) = BAR_SIG.lock() {
                        *sig = None;
                    }
                }
            }
        }
        return;
    }
    let Some(window) = ensure_taskbar_window(app) else {
        return;
    };
    let Some(hwnd) = raw_hwnd(&window) else {
        return;
    };
    if !unsafe { IsWindow(hwnd).as_bool() } {
        return;
    }
    let Some(bar) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), None).ok() }) else {
        return;
    };
    LYRIC_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    TASKBAR_HWND.store(bar.0 as isize, Ordering::Relaxed);
    ensure_taskbar_owner(hwnd, bar);
    let mut bar_rect = RECT::default();
    if unsafe { GetWindowRect(bar, &mut bar_rect) }.is_err() {
        return;
    }
    let sig = (
        bar.0 as isize,
        bar_rect.right - bar_rect.left,
        bar_rect.bottom - bar_rect.top,
        unsafe { GetDpiForWindow(bar) },
    );
    let stable = BAR_SIG.lock().map(|s| *s == Some(sig)).unwrap_or(false);
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let iconic = unsafe { IsIconic(hwnd).as_bool() };
    let drifted = if visible && !iconic {
        let mut cur = RECT::default();
        let got_rect = unsafe { GetWindowRect(hwnd, &mut cur).is_ok() };
        got_rect
            && LAST_GEOM
                .lock()
                .ok()
                .and_then(|g| *g)
                .is_some_and(|g| (cur.left - g.x).abs() > 2 || (cur.top - g.y).abs() > 2)
    } else {
        false
    };
    let fullscreen = foreground_is_fullscreen();
    if fullscreen_persisting(fullscreen) {
        if visible {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            if let Ok(mut s) = BAR_SIG.lock() {
                *s = None;
            }
        }
        return;
    }
    if !visible || iconic || drifted {
        // 全屏宽限期内如果窗口已被隐藏，先保持隐藏，等前台恢复普通窗口再显示。
        if fullscreen {
            return;
        }
        // 点击「显示桌面」（Win+D）会把工具窗最小化或移离任务栏，立即无焦点恢复并重放。
        if iconic {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        if let Ok(mut last) = LAST_GEOM.lock() {
            *last = None;
        }
        if let Err(e) = place_window(app, &window, true) {
            eprintln!("taskbar refresh failed: {e}");
        }
        return;
    }
    // 开始菜单、任务栏预览、系统菜单等 Shell 弹层打开期间不重排、不抢 z-order，
    // 否则 UIA 采样会把弹层当成占用区，导致歌词条跳到中间或直接消失。
    if shell_popup_active() {
        return;
    }
    let above = is_window_above(hwnd, bar);
    if !above {
        ensure_above_taskbar(hwnd, bar);
    }
    // 图标区左右（200ms）与靠左/靠右（600ms）定期重测布局，避免打开应用或托盘增减后遮挡。
    let sync_interval = match settings.taskbar_pos.as_str() {
        "before_icons" | "after_icons" => Some(ICON_FOLLOW_INTERVAL),
        "left" | "right" => Some(Duration::from_millis(600)),
        _ => None,
    };
    let icon_due = sync_interval
        .map(|interval| {
            LAST_ICON_SYNC
                .lock()
                .map(|mut last| {
                    let due = last.map_or(true, |t| t.elapsed() >= interval);
                    if due {
                        *last = Some(Instant::now());
                    }
                    due
                })
                .unwrap_or(true)
        })
        .unwrap_or(false);
    if stable && above && !icon_due {
        return;
    }
    if let Err(e) = place_window(app, &window, false) {
        eprintln!("taskbar refresh failed: {e}");
    }
}

fn raw_hwnd(window: &WebviewWindow) -> Option<HWND> {
    window
        .hwnd()
        .ok()
        .map(|h| HWND(h.0 as *mut core::ffi::c_void))
}

/// 获取有效的任务栏歌词窗口；窗口失效时在 Tauri 主线程重建，兼容 Explorer 重启等场景。
fn ensure_taskbar_window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(window) = app.get_webview_window("taskbar") {
        if let Some(hwnd) = raw_hwnd(&window) {
            if unsafe { IsWindow(hwnd).as_bool() } {
                return Some(window);
            }
        }
    }
    schedule_taskbar_recreate(app);
    None
}

fn schedule_taskbar_recreate(app: &AppHandle) {
    if RECREATING.swap(true, Ordering::Relaxed) {
        return;
    }
    let handle = app.clone();
    let dispatcher = app.clone();
    let dispatched = dispatcher.run_on_main_thread(move || {
        let result = (|| -> tauri::Result<()> {
            if let Some(old) = handle.get_webview_window("taskbar") {
                let _ = old.destroy();
            }
            let window = WebviewWindowBuilder::new(
                &handle,
                "taskbar",
                WebviewUrl::App("taskbar.html".into()),
            )
            .title("InlayLyric 任务栏歌词")
            .inner_size(240.0, 40.0)
            .resizable(false)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible(false)
            .focused(false)
            .build()?;
            tune_window(&window);
            install_zorder_hook();
            if let Ok(mut link) = OWNER_LINK.lock() {
                *link = None;
            }
            if let Ok(mut until) = OWNER_RETRY_AFTER.lock() {
                *until = None;
            }
            LYRIC_HWND.store(0, Ordering::Relaxed);
            if let Ok(mut last) = LAST_GEOM.lock() {
                *last = None;
            }
            if let Ok(mut sig) = BAR_SIG.lock() {
                *sig = None;
            }
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("taskbar window recreate failed: {e}");
        }
        RECREATING.store(false, Ordering::Relaxed);
    });
    if dispatched.is_err() {
        RECREATING.store(false, Ordering::Relaxed);
    }
}

fn is_window_above(top: HWND, bottom: HWND) -> bool {
    unsafe {
        let mut cur = GetWindow(bottom, GW_HWNDPREV).ok();
        let mut steps = 0;
        while let Some(h) = cur {
            if h == top {
                return true;
            }
            cur = GetWindow(h, GW_HWNDPREV).ok();
            steps += 1;
            if steps > 4096 {
                break;
            }
        }
    }
    false
}

/// 把任务栏设为歌词窗的 owner：owned window 始终排在 owner 之上，点击任务栏切换应用时不会短暂被任务栏盖住。
/// 开始菜单打开期间系统会临时隐藏 GW_OWNER，此时不重设同一 owner，避免打断系统弹层 z-order。
fn ensure_taskbar_owner(hwnd: HWND, bar: HWND) {
    let pair = (hwnd.0 as isize, bar.0 as isize);
    if OWNER_LINK.lock().map(|link| *link == Some(pair)).unwrap_or(false) {
        return;
    }
    if shell_popup_active() {
        return;
    }
    if OWNER_RETRY_AFTER.lock().map(|until| until.map_or(false, |t| Instant::now() < t)).unwrap_or(false) {
        return;
    }
    unsafe {
        if GetWindow(hwnd, GW_OWNER).ok() == Some(bar) {
            if let Ok(mut link) = OWNER_LINK.lock() {
                *link = Some(pair);
            }
            return;
        }
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, bar.0 as isize);
        if GetWindow(hwnd, GW_OWNER).ok() == Some(bar) {
            if let Ok(mut link) = OWNER_LINK.lock() {
                *link = Some(pair);
            }
            if let Ok(mut until) = OWNER_RETRY_AFTER.lock() {
                *until = None;
            }
        } else if let Ok(mut until) = OWNER_RETRY_AFTER.lock() {
            *until = Some(Instant::now() + Duration::from_secs(5));
        }
    }
}

/// 开始菜单、Shell 弹层、任务栏预览或菜单处于前台时，不去抢 z-order，避免和系统弹层打架。
fn shell_popup_active() -> bool {
    if MENU_OPEN.load(Ordering::Relaxed) {
        return true;
    }
    unsafe {
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(0, &mut gui).is_ok()
            && (gui.flags.0 & (GUI_INMENUMODE.0 | GUI_POPUPMENUMODE.0 | GUI_SYSTEMMENUMODE.0)) != 0
        {
            return true;
        }
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let mut buf = [0u16; 64];
        let len = GetClassNameW(fg, &mut buf);
        if len <= 0 {
            return false;
        }
        let class = String::from_utf16_lossy(&buf[..len as usize]);
        matches!(
            class.as_str(),
            "Windows.UI.Core.CoreWindow"
                | "XamlExplorerHostIslandWindow"
                | "TaskListThumbnailWnd"
                | "ForegroundStaging"
                | "MultitaskingViewFrame"
                | "#32768"
        )
    }
}

/// 任务栏自身也是置顶窗口；失序时插到任务栏上方最近的 Shell 弹层之下，避免压在预览/菜单上面。
fn ensure_above_taskbar(hwnd: HWND, bar: HWND) {
    ensure_taskbar_owner(hwnd, bar);
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            return;
        }
        if is_window_above(hwnd, bar) || shell_popup_active() {
            return;
        }
        let prev = GetWindow(bar, GW_HWNDPREV).ok();
        if prev == Some(hwnd) {
            return;
        }
        // 只有当任务栏自己位于置顶链首（前面没有预览/菜单）时才用 HWND_TOPMOST，
        // 否则插到任务栏上方那个 Shell 弹层下面，保持紧贴任务栏且不盖住系统弹层。
        let bar_topmost = (GetWindowLongPtrW(bar, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize) != 0;
        if prev.is_none() && !bar_topmost {
            return;
        }
        let after = prev.unwrap_or(HWND_TOPMOST);
        let _ = SetWindowPos(
            hwnd,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

/// 安装前台切换 / z-order 重排监听：点击任务栏切换应用时任务栏会瞬间压到歌词条上方，立即抢回顶层。
fn install_zorder_hook() {
    HOOK_ONCE.call_once(|| {
        std::thread::spawn(|| unsafe {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let proc: WINEVENTPROC = Some(zorder_event_proc);
            let fg = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                proc,
                0,
                0,
                flags,
            );
            let mut explorer_pid = 0u32;
            if let Ok(bar) = FindWindowW(w!("Shell_TrayWnd"), None) {
                GetWindowThreadProcessId(bar, Some(&mut explorer_pid));
            }
            let reorder = SetWinEventHook(
                EVENT_OBJECT_REORDER,
                EVENT_OBJECT_REORDER,
                None,
                proc,
                explorer_pid,
                0,
                flags,
            );
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWinEvent(fg);
            let _ = UnhookWinEvent(reorder);
        });
    });
}

unsafe extern "system" fn zorder_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND || (event == EVENT_OBJECT_REORDER && _id_object == 0) {
        raise_above_taskbar_now();
    }
}

fn raise_above_taskbar_now() {
    let raw = LYRIC_HWND.load(Ordering::Relaxed);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut core::ffi::c_void);
    let bar = {
        let bar_raw = TASKBAR_HWND.load(Ordering::Relaxed);
        if bar_raw != 0 {
            HWND(bar_raw as *mut core::ffi::c_void)
        } else {
            match unsafe { FindWindowW(w!("Shell_TrayWnd"), None) } {
                Ok(h) => h,
                Err(_) => return,
            }
        }
    };
    unsafe {
        if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() || !IsWindow(bar).as_bool() {
            return;
        }
        ensure_above_taskbar(hwnd, bar);
    }
}

/// 前台窗口铺满整个显示器时（全屏视频或游戏），任务栏歌词跟随任务栏一起隐藏。
fn foreground_is_fullscreen() -> bool {
    unsafe {
        if shell_popup_active() {
            return false;
        }
        let foreground = GetForegroundWindow();
        if foreground.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(foreground, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        if let Ok(bar) = FindWindowW(w!("Shell_TrayWnd"), None) {
            let mut bar_pid = 0u32;
            GetWindowThreadProcessId(bar, Some(&mut bar_pid));
            if bar_pid != 0 && pid == bar_pid {
                return false;
            }
        }
        let ex = GetWindowLongPtrW(foreground, GWL_EXSTYLE);
        if (ex & WS_EX_TOOLWINDOW.0 as isize) != 0
            || (ex & WS_EX_LAYERED.0 as isize) != 0 && (ex & WS_EX_TRANSPARENT.0 as isize) != 0
        {
            return false;
        }
        let mut cls = [0u16; 64];
        let cls_len = GetClassNameW(foreground, &mut cls).max(0) as usize;
        let cls_name = String::from_utf16_lossy(&cls[..cls_len]);
        if matches!(cls_name.as_str(), "Progman" | "WorkerW") {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(foreground, &mut rect).is_err() {
            return false;
        }
        let monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST);
        if let Ok(bar) = FindWindowW(w!("Shell_TrayWnd"), None) {
            let bar_monitor = MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST);
            if monitor != bar_monitor {
                return false;
            }
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        let screen = info.rcMonitor;
        rect.left <= screen.left
            && rect.top <= screen.top
            && rect.right >= screen.right
            && rect.bottom >= screen.bottom
    }
}

/// 仅在全屏前台持续超过宽限期时返回 true，避免点击任务栏切换应用时的瞬时前台窗口造成隐藏闪烁。
fn fullscreen_persisting(fullscreen: bool) -> bool {
    let now = Instant::now();
    if fullscreen {
        let Ok(mut since) = FULLSCREEN_SINCE.lock() else {
            return false;
        };
        let start = *since.get_or_insert(now);
        now.duration_since(start) >= FULLSCREEN_GRACE
    } else {
        if let Ok(mut since) = FULLSCREEN_SINCE.lock() {
            *since = None;
        }
        false
    }
}

fn tune_window(window: &WebviewWindow) {
    let Some(hwnd) = raw_hwnd(window) else {
        return;
    };
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = ex | WS_EX_NOACTIVATE.0 as isize | WS_EX_TOOLWINDOW.0 as isize;
        if next != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        }
    }
}

fn spans_close(a: Option<(i32, i32)>, b: Option<(i32, i32)>) -> bool {
    match (a, b) {
        (Some((a0, a1)), Some((b0, b1))) => (a0 - b0).abs() <= 2 && (a1 - b1).abs() <= 2,
        (None, None) => true,
        _ => false,
    }
}

/// 任务栏图标开关时，Windows 会让图标经历一段位移/缩放动画。
/// 应用区范围需要连续两次测量接近一致才替换当前布局，避免被动画中间帧或无关托盘 1px 抖动拖累。
fn stabilize_icon_layout(metrics: &TaskbarMetrics) -> Option<IconLayout> {
    let key = (
        metrics.hwnd,
        metrics.bar.left,
        metrics.bar.top,
        metrics.bar.right,
        metrics.bar.bottom,
    );
    let measured = IconLayout {
        apps: metrics.apps,
        gaps: metrics.gaps.clone(),
    };
    let mut guard = ICON_FILTER.lock().ok()?;
    match guard.as_mut() {
        Some(filter) if filter.key == key => {
            if measured.apps.is_none() {
                return Some(filter.accepted.clone());
            }
            if spans_close(filter.last.apps, measured.apps) {
                filter.accepted = measured.clone();
            } else {
                filter.last = measured;
            }
            Some(filter.accepted.clone())
        }
        _ => {
            if measured.apps.is_none() {
                return None;
            }
            *guard = Some(IconFilter {
                key,
                accepted: measured.clone(),
                last: measured.clone(),
            });
            Some(measured)
        }
    }
}

fn place_window(app: &AppHandle, window: &WebviewWindow, reveal: bool) -> Result<(), String> {
    let settings = app.state::<AppState>().settings_snapshot();
    let target_hwnd = raw_hwnd(window);
    let mut metrics = match measure_taskbar(target_hwnd) {
        Some(metrics) => metrics,
        None => {
            if shell_popup_active() {
                return Ok(());
            }
            return Err("未找到任务栏".to_string());
        }
    };
    if shell_popup_active() {
        return Ok(());
    }
    let follows_icons = matches!(settings.taskbar_pos.as_str(), "before_icons" | "after_icons");
    if follows_icons {
        if let Some(layout) = stabilize_icon_layout(&metrics) {
            match layout.apps {
                Some(apps) => {
                    metrics.apps = Some(apps);
                    metrics.gaps = layout.gaps;
                    if let Ok(mut last) = LAST_APPS.lock() {
                        *last = Some((apps, Instant::now()));
                    }
                }
                None => {
                    // UIA 暂时读不到应用区时沿用最近一次有效范围，绝不回退到居中。
                    if let Ok(last) = LAST_APPS.lock() {
                        if let Some((apps, at)) = *last {
                            if at.elapsed() < Duration::from_secs(3) {
                                metrics.apps = Some(apps);
                            } else {
                                return Ok(());
                            }
                        } else {
                            return Ok(());
                        }
                    }
                }
            }
        } else {
            return Ok(());
        }
    } else if let Ok(mut filter) = ICON_FILTER.lock() {
        *filter = None;
    }
    if let Ok(mut sig) = BAR_SIG.lock() {
        *sig = Some(metrics_sig(&metrics));
    }
    let scale = metrics.scale;
    let bar = metrics.bar;
    let bar_h = bar.bottom - bar.top;
    let thickness_dip = bar_h as f64 / scale;
    if thickness_dip < MIN_TASKBAR_THICKNESS {
        if let Some(hwnd) = target_hwnd {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        if let Ok(mut last) = LAST_GEOM.lock() {
            *last = None;
        }
        return Ok(());
    }
    let margin = (SIDE_MARGIN * scale).round() as i32;
    let gap = (ICON_GAP * scale).round() as i32;
    // 优先按用户所选方位锁定本侧空隙，宽度收窄在本侧空隙内，避免空间略紧时整条跨屏跳到另一侧。
    let preferred_gap = pick_preferred_gap(
        &metrics.gaps,
        metrics.apps,
        &settings.taskbar_pos,
        scale,
        margin,
    );
    let gap_cap_dip = match preferred_gap {
        Some((start, end)) => (end - start) as f64 / scale - 2.0 * SIDE_MARGIN,
        None => metrics
            .gaps
            .iter()
            .map(|&(start, end)| (end - start) as f64 / scale - 2.0 * SIDE_MARGIN)
            .fold(0.0, f64::max),
    };
    let width_logical = clamp_capsule_width(settings.taskbar_width as f64, gap_cap_dip);
    let height_logical = clamp_capsule_height(settings.taskbar_height as f64, thickness_dip);
    let width = (width_logical * scale).round().max(1.0) as i32;
    let height = (height_logical * scale).round().max(1.0) as i32;
    let icons_center_y = match metrics.apps_center_y {
        Some(cy) => {
            if let Ok(mut last) = LAST_APPS_Y.lock() {
                *last = Some((cy, Instant::now()));
            }
            Some(cy)
        }
        None => LAST_APPS_Y
            .lock()
            .ok()
            .and_then(|last| *last)
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(3))
            .map(|(cy, _)| cy),
    };
    let y = capsule_y_aligned(bar, height, scale, &settings.taskbar_valign, icons_center_y);

    let ratio = if settings.taskbar_custom_ratio.is_finite() {
        settings.taskbar_custom_ratio.clamp(0.0, 1.0) as f64
    } else {
        0.5
    };
    let center_x = bar.left + (bar.right - bar.left - width) / 2;
    let desired = match settings.taskbar_pos.as_str() {
        "left" => bar.left + margin,
        "center" => center_x,
        "before_icons" => metrics
            .apps
            .map(|(start, _)| start - gap - width)
            .unwrap_or(center_x),
        "right" => bar.right - margin - width,
        "custom" => custom_x(bar.left, bar.right, width, margin, ratio),
        _ => metrics
            .apps
            .map(|(_, end)| end + gap)
            .unwrap_or(center_x),
    };

    // 居中/自定义直接使用目标位置；其余预设优先落在本侧空隙内，放不下再回退全局最近空隙。
    let base_x = if matches!(settings.taskbar_pos.as_str(), "custom" | "center") {
        desired
    } else if let Some((g_start, g_end)) = preferred_gap {
        let lo = g_start + margin;
        let hi = g_end - margin - width;
        if hi >= lo {
            desired.clamp(lo, hi)
        } else {
            place_in_gaps(&metrics, desired, width, margin)
        }
    } else {
        place_in_gaps(&metrics, desired, width, margin)
    };
    let x = base_x.clamp(bar.left + margin, (bar.right - width - margin).max(bar.left + margin));
    let hwnd = target_hwnd.ok_or_else(|| "任务栏歌词窗口不可用".to_string())?;
    if !unsafe { IsWindow(hwnd).as_bool() } {
        return Err("任务栏歌词窗口已失效".to_string());
    }
    let pad_x = (PAD_X_DIP * scale).round() as i32;
    let pad_top = (PAD_TOP_DIP * scale).round() as i32;
    let pad_bottom = (PAD_BOTTOM_DIP * scale).round() as i32;
    let win_x = x - pad_x;
    let win_y = y - pad_top;
    let win_w = width + pad_x * 2;
    let win_h = height + pad_top + pad_bottom;
    let geom = Geom { hwnd: hwnd.0 as isize, x: win_x, y: win_y, width: win_w, height: win_h };
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let bar_hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), None).ok() };
    if let Some(bar) = bar_hwnd {
        ensure_taskbar_owner(hwnd, bar);
    }
    if !reveal && visible {
        let same = LAST_GEOM.lock().map(|last| *last == Some(geom)).unwrap_or(false);
        if same {
            if let Some(bar) = bar_hwnd {
                ensure_above_taskbar(hwnd, bar);
            }
            return Ok(());
        }
    }
    if !app.state::<AppState>().settings_snapshot().taskbar_lyrics {
        return Ok(());
    }
    let mut flags = SWP_NOACTIVATE;
    if reveal || !visible {
        flags |= SWP_SHOWWINDOW;
    }
    unsafe {
        SetWindowPos(hwnd, HWND::default(), win_x, win_y, win_w, win_h, flags | SWP_NOZORDER)
            .map_err(|e| e.to_string())?;
        if let Some(bar_hwnd) = bar_hwnd {
            ensure_above_taskbar(hwnd, bar_hwnd);
        }
    }
    if let Ok(mut last) = LAST_GEOM.lock() {
        *last = Some(geom);
    }
    Ok(())
}

/// 胶囊高度：吸附在 24–40 DIP 内，同时不超过任务栏厚度减上下余量。
fn clamp_capsule_height(user_height: f64, thickness_dip: f64) -> f64 {
    let height = if user_height.is_finite() { user_height } else { 32.0 };
    let upper = HEIGHT_MAX.min(thickness_dip - HEIGHT_MARGIN).max(HEIGHT_MIN);
    height.clamp(HEIGHT_MIN, upper)
}

/// 胶囊在任务栏可见面板内垂直居中。
fn capsule_y(bar: RECT, height: i32, scale: f64) -> i32 {
    let border = (TASKBAR_TOP_BORDER * scale).round() as i32;
    let panel_h = (bar.bottom - bar.top - border).max(1);
    bar.top + border + ((panel_h - height) / 2).max(0)
}

/// 按垂直对齐配置计算胶囊顶部坐标：center 在可见面板内居中；icons 对齐任务栏图标中线并钳制在可见面板内。
fn capsule_y_aligned(bar: RECT, height: i32, scale: f64, valign: &str, icons_center_y: Option<i32>) -> i32 {
    if valign == "icons" {
        if let Some(cy) = icons_center_y {
            let border = (TASKBAR_TOP_BORDER * scale).round() as i32;
            let lo = bar.top + border;
            let hi = (bar.bottom - height).max(lo);
            return (cy - height / 2).clamp(lo, hi);
        }
    }
    capsule_y(bar, height, scale)
}

/// 胶囊宽度：吸附在 160–700 DIP 内，同时不超过任务栏最大空闲空隙。
fn clamp_capsule_width(user_width: f64, gap_cap_dip: f64) -> f64 {
    let width = if user_width.is_finite() { user_width } else { 240.0 };
    let upper = WIDTH_MAX.min(gap_cap_dip.max(WIDTH_MIN));
    width.clamp(WIDTH_MIN, upper)
}

/// 自定义位置：按 0..1 的比例落在任务栏可移动行程内。
fn custom_x(bar_left: i32, bar_right: i32, width: i32, margin: i32, ratio: f64) -> i32 {
    let travel = (bar_right - bar_left - width - 2 * margin).max(0);
    let ratio = if ratio.is_finite() { ratio.clamp(0.0, 1.0) } else { 0.5 };
    bar_left + margin + (ratio * travel as f64).round() as i32
}

/// 按用户选定方位挑选最贴合且至少能放下最小胶囊（WIDTH_MIN）的目标空隙。
fn pick_preferred_gap(
    gaps: &[(i32, i32)],
    apps: Option<(i32, i32)>,
    pos: &str,
    scale: f64,
    margin: i32,
) -> Option<(i32, i32)> {
    let min_px = (WIDTH_MIN * scale).round() as i32 + 2 * margin;
    let usable = |&(s, e): &(i32, i32)| e - s >= min_px;
    match pos {
        "before_icons" => {
            let (app_start, _) = apps?;
            gaps.iter()
                .copied()
                .filter(|g| usable(g) && g.1 <= app_start + margin)
                .max_by_key(|g| g.1)
        }
        "after_icons" => {
            let (_, app_end) = apps?;
            gaps.iter()
                .copied()
                .filter(|g| usable(g) && g.0 >= app_end - margin)
                .min_by_key(|g| g.0)
        }
        "left" => gaps.iter().copied().filter(usable).min_by_key(|g| g.0),
        "right" => gaps.iter().copied().filter(usable).max_by_key(|g| g.1),
        _ => None,
    }
}

fn place_in_gaps(metrics: &TaskbarMetrics, desired: i32, width: i32, margin: i32) -> i32 {
    let bar = metrics.bar;
    let mut best: Option<(i32, i32)> = None;
    for &(start, end) in &metrics.gaps {
        let lo = start + margin;
        let hi = end - margin - width;
        if hi < lo {
            continue;
        }
        let candidate = desired.clamp(lo, hi);
        let distance = (candidate - desired).abs();
        if best.map(|(_, d)| distance < d).unwrap_or(true) {
            best = Some((candidate, distance));
        }
    }
    best.map(|(x, _)| x)
        .unwrap_or_else(|| desired.clamp(bar.left, (bar.right - width).max(bar.left)))
}

fn measure_taskbar(exclude: Option<HWND>) -> Option<TaskbarMetrics> {
    unsafe {
        let bar = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        let mut bar_rect = RECT::default();
        GetWindowRect(bar, &mut bar_rect).ok()?;
        if bar_rect.right <= bar_rect.left || bar_rect.bottom <= bar_rect.top {
            return None;
        }
        let dpi = GetDpiForWindow(bar);
        let scale = if dpi > 0 { dpi as f64 / 96.0 } else { 1.0 };
        let controls = read_controls(bar, bar_rect, exclude);
        let mut occupied: Vec<(i32, i32)> = controls.iter().map(|c| c.span).collect();
        let apps = app_span(&controls);
        let apps_center_y = app_center_y(&controls);

        if occupied.is_empty() {
            occupied.push((bar_rect.left, bar_rect.left + (96.0 * scale) as i32));
            if let Ok(tray) = FindWindowExW(bar, None, w!("TrayNotifyWnd"), None) {
                let mut tray_rect = RECT::default();
                if GetWindowRect(tray, &mut tray_rect).is_ok() && tray_rect.right > tray_rect.left {
                    occupied.push((tray_rect.left, tray_rect.right));
                } else {
                    occupied.push((bar_rect.right - (220.0 * scale) as i32, bar_rect.right));
                }
            }
        }
        let gaps = complement(bar_rect.left, bar_rect.right, occupied);
        Some(TaskbarMetrics { hwnd: bar.0 as isize, bar: bar_rect, scale, apps, apps_center_y, gaps })
    }
}

struct ControlSpan {
    span: (i32, i32),
    vspan: (i32, i32),
    id: String,
}

fn is_taskbar_app_id(id: &str) -> bool {
    id.starts_with("Appid:") || matches!(id, "StartButton" | "SearchButton" | "TaskViewButton")
}

fn app_span(controls: &[ControlSpan]) -> Option<(i32, i32)> {
    let mut span: Option<(i32, i32)> = None;
    for control in controls {
        if !is_taskbar_app_id(&control.id) {
            continue;
        }
        span = Some(match span {
            Some((start, end)) => (start.min(control.span.0), end.max(control.span.1)),
            None => control.span,
        });
    }
    span
}

/// 计算任务栏应用图标区垂直中线（取各图标中心 y 的中位数，避免个别异常控件偏移）。
fn app_center_y(controls: &[ControlSpan]) -> Option<i32> {
    let mut ys: Vec<i32> = controls
        .iter()
        .filter(|c| is_taskbar_app_id(&c.id) && c.vspan.1 > c.vspan.0)
        .map(|c| (c.vspan.0 + c.vspan.1 + 1) / 2)
        .collect();
    if ys.is_empty() {
        return None;
    }
    ys.sort_unstable();
    Some(ys[ys.len() / 2])
}

fn complement(left: i32, right: i32, mut occupied: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
    occupied.retain(|&(a, b)| b > a);
    occupied.sort_by_key(|s| s.0);
    let mut gaps = Vec::new();
    let mut cursor = left;
    for (start, end) in occupied {
        let start = start.max(left);
        let end = end.min(right);
        if start > cursor {
            gaps.push((cursor, start));
        }
        cursor = cursor.max(end);
    }
    if cursor < right {
        gaps.push((cursor, right));
    }
    if gaps.is_empty() {
        gaps.push((left, right));
    }
    gaps
}

#[allow(non_upper_case_globals)]
unsafe fn read_controls(bar: HWND, bar_rect: RECT, exclude: Option<HWND>) -> Vec<ControlSpan> {
    let mut result = Vec::new();
    let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
    let initialized = hr.is_ok();
    let own_pid = std::process::id();
    let mut excluded_pids = vec![own_pid];
    let mut exclude_rect: Option<RECT> = None;
    let mut bar_pid = 0u32;
    let _ = GetWindowThreadProcessId(bar, Some(&mut bar_pid));
    if let Some(ex) = exclude {
        let mut rect = RECT::default();
        if GetWindowRect(ex, &mut rect).is_ok() {
            exclude_rect = Some(rect);
        }
        let mut pending = vec![ex];
        while let Some(parent) = pending.pop() {
            if let Ok(mut child) = GetWindow(parent, GW_CHILD) {
                while !child.0.is_null() {
                    let mut pid = 0u32;
                    let _ = GetWindowThreadProcessId(child, Some(&mut pid));
                    if pid != 0 && !excluded_pids.contains(&pid) {
                        excluded_pids.push(pid);
                    }
                    pending.push(child);
                    match GetWindow(child, GW_HWNDNEXT) {
                        Ok(next) => child = next,
                        Err(_) => break,
                    }
                }
            }
        }
    }
    let exclude_title = exclude
        .map(|hwnd| {
            let mut title = [0u16; 128];
            let len = GetWindowTextW(hwnd, &mut title).max(0) as usize;
            String::from_utf16_lossy(&title[..len])
        })
        .unwrap_or_default();
    let automation: Result<IUIAutomation, _> =
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER);
    if let Ok(uia) = automation {
        if let Ok(root) = uia.ElementFromHandle(bar) {
            if let Ok(condition) = uia.RawViewCondition() {
                if let Ok(elements) = root.FindAll(TreeScope_Descendants, &condition) {
                    let count = elements.Length().unwrap_or(0);
                    let bar_len = bar_rect.right - bar_rect.left;
                    let thickness = bar_rect.bottom - bar_rect.top;
                    for index in 0..count {
                        let Ok(element) = elements.GetElement(index) else { continue };
                        // 歌词窗以任务栏为 owner 后也会出现在任务栏 UIA 树里，测量空隙时必须排除自己；
                        // WebView2 子内容属于独立进程，需要连同子窗口进程一起排除，
                        // 否则胶囊较高时内部元素会被当成占用区，把空闲区切碎并导致位置来回跳。
                        let pid = element.CurrentProcessId().ok().map(|p| p as u32).unwrap_or(0);
                        if excluded_pids.contains(&pid) {
                            continue;
                        }
                        if let Some(ex) = exclude {
                            if let Ok(native) = element.CurrentNativeWindowHandle() {
                                if !native.0.is_null()
                                    && (native == ex || GetAncestor(native, GA_ROOT) == ex)
                                {
                                    continue;
                                }
                            }
                        }
                        let Ok(offscreen) = element.CurrentIsOffscreen() else { continue };
                        if offscreen.as_bool() {
                            continue;
                        }
                        let Ok(raw) = element.CurrentBoundingRectangle() else { continue };
                        if let Some(rect) = exclude_rect {
                            let cx = (raw.left + raw.right) / 2;
                            let cy = (raw.top + raw.bottom) / 2;
                            if cx >= rect.left
                                && cx < rect.right
                                && cy >= rect.top
                                && cy < rect.bottom
                                && (pid == 0 || pid != bar_pid)
                            {
                                continue;
                            }
                        }
                        if !strip_like(raw, bar_rect) {
                            continue;
                        }
                        let Ok(kind) = element.CurrentControlType() else { continue };
                        let known = matches!(
                            kind,
                            UIA_ButtonControlTypeId
                                | UIA_CheckBoxControlTypeId
                                | UIA_ComboBoxControlTypeId
                                | UIA_EditControlTypeId
                                | UIA_HyperlinkControlTypeId
                                | UIA_ListItemControlTypeId
                                | UIA_MenuItemControlTypeId
                                | UIA_PaneControlTypeId
                                | UIA_ProgressBarControlTypeId
                                | UIA_SliderControlTypeId
                                | UIA_SplitButtonControlTypeId
                                | UIA_TabItemControlTypeId
                                | UIA_TextControlTypeId
                        );
                        if !known && kind != UIA_GroupControlTypeId {
                            continue;
                        }
                        if kind == UIA_GroupControlTypeId {
                            let id = element
                                .GetCurrentPropertyValue(UIA_AutomationIdPropertyId)
                                .ok()
                                .map(|v| v.to_string())
                                .unwrap_or_default();
                            if !id.starts_with("SystemTrayIcon") {
                                continue;
                            }
                        }
                        let start = raw.left.max(bar_rect.left);
                        let end = raw.right.min(bar_rect.right);
                        let length = end - start;
                        if length <= 0 || length * 100 >= bar_len * 85 {
                            continue;
                        }
                        let cross = raw.bottom - raw.top;
                        if cross <= 0 || cross * 2 < thickness {
                            continue;
                        }
                        if kind == UIA_PaneControlTypeId {
                            let name = element.CurrentName().map(|v| v.to_string()).unwrap_or_default();
                            if name.trim().is_empty() || length * 2 > bar_len {
                                continue;
                            }
                            if !exclude_title.is_empty() && name.contains(&exclude_title) {
                                continue;
                            }
                        }
                        let id = if kind == UIA_ButtonControlTypeId {
                            element
                                .GetCurrentPropertyValue(UIA_AutomationIdPropertyId)
                                .ok()
                                .map(|v| v.to_string())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        };
                        result.push(ControlSpan { span: (start, end), vspan: (raw.top, raw.bottom), id });
                    }
                }
            }
        }
    }
    if initialized {
        CoUninitialize();
    }
    let _ = IsWindowVisible(bar);
    let _ = UIA_ControlTypePropertyId;
    result
}

fn strip_like(raw: RECT, bar: RECT) -> bool {
    if raw.right <= raw.left || raw.bottom <= raw.top {
        return false;
    }
    let overlap = (raw.bottom.min(bar.bottom) - raw.top.max(bar.top)).max(0);
    overlap * 2 >= raw.bottom - raw.top
}

/// 打开任务栏右键菜单：使用应用自己的置顶弹层窗口，不抢前台。
pub fn show_menu(app: &AppHandle, _window: &WebviewWindow) -> Result<(), String> {
    let menu_window = ensure_menu_window(app).ok_or_else(|| "无法创建任务栏菜单窗口".to_string())?;
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return Err("无法获取鼠标位置".to_string());
        }
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT { left: 0, top: 0, right: pt.x + 232, bottom: pt.y }
        };
        let bar_dpi = FindWindowW(w!("Shell_TrayWnd"), None)
            .ok()
            .map(|bar| GetDpiForWindow(bar))
            .filter(|dpi| *dpi > 0)
            .unwrap_or(96);
        let scale = bar_dpi as f64 / 96.0;
        let width = (MENU_WIDTH * scale).round() as i32;
        let height = (MENU_HEIGHT * scale).round() as i32;
        let pad_x = (MENU_PAD_X * scale).round() as i32;
        let x = (pt.x - pad_x).min(work.right - width).max(work.left);
        let y = (pt.y - height)
            .min(work.bottom - height)
            .max(work.top);
        MENU_FLYOUT.store(0, Ordering::Relaxed);
        let _ = menu_window.set_size(LogicalSize::new(MENU_WIDTH, MENU_HEIGHT));
        let _ = menu_window.set_position(tauri::PhysicalPosition::new(x, y));
        let _ = menu_window.show();
        let _ = menu_window.set_focus();
        MENU_OPEN.store(true, Ordering::Relaxed);
    }
    let settings = app.state::<AppState>().settings_snapshot();
    let _ = menu_window.emit("menu-refresh", &settings);
    Ok(())
}

fn ensure_menu_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("taskbar-menu")
}

/// 调整菜单高度并保持底边位置不变。
pub fn resize_menu(app: &AppHandle, height: f64) -> Result<(), String> {
    let window = ensure_menu_window(app).ok_or_else(|| "无法创建任务栏菜单窗口".to_string())?;
    let height = height.clamp(120.0, 600.0);
    let side = MENU_FLYOUT.load(Ordering::Relaxed);
    let width = if side == 0 {
        MENU_WIDTH
    } else {
        MENU_WIDTH + MENU_GAP + SUBMENU_WIDTH
    };
    let old = window.outer_size().map_err(|e| e.to_string())?;
    window
        .set_size(LogicalSize::new(width, height))
        .map_err(|e| e.to_string())?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let new_height = (height * scale).round() as i32;
    if let Ok(pos) = window.outer_position() {
        let y = pos.y + old.height as i32 - new_height;
        let _ = window.set_position(PhysicalPosition::new(pos.x, y));
    }
    Ok(())
}

/// 在光标所在屏幕的一侧展开/收起二级菜单，返回展开方向。
pub fn set_menu_flyout(app: &AppHandle, open: bool) -> Result<String, String> {
    let window = ensure_menu_window(app).ok_or_else(|| "无法创建任务栏菜单窗口".to_string())?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let old = window.outer_size().map_err(|e| e.to_string())?;
    let pos = window.outer_position().map_err(|e| e.to_string())?;
    let cur = MENU_FLYOUT.load(Ordering::Relaxed);
    let main_w = (MENU_WIDTH * scale).round() as i32;
    let sub_w = (SUBMENU_WIDTH * scale).round() as i32;
    let gap = (MENU_GAP * scale).round() as i32;
    let main_x = if cur == 1 {
        pos.x + old.width as i32 - main_w
    } else {
        pos.x
    };
    let old_h = old.height as f64 / scale;
    if !open {
        MENU_FLYOUT.store(0, Ordering::Relaxed);
        window
            .set_size(LogicalSize::new(MENU_WIDTH, old_h))
            .map_err(|e| e.to_string())?;
        window
            .set_position(PhysicalPosition::new(main_x, pos.y))
            .map_err(|e| e.to_string())?;
        return Ok("none".to_string());
    }
    let work = unsafe {
        let monitor = MonitorFromPoint(
            POINT {
                x: main_x,
                y: pos.y + old.height as i32 - 1,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: main_x,
                top: pos.y,
                right: main_x + main_w + gap + sub_w,
                bottom: pos.y + old.height as i32,
            }
        }
    };
    let full_w = main_w + gap + sub_w;
    let (side, new_x) = if main_x + full_w <= work.right {
        (2u8, main_x)
    } else if main_x - gap - sub_w >= work.left {
        (1u8, main_x - gap - sub_w)
    } else if work.right - (main_x + main_w) >= main_x - work.left {
        (2u8, (main_x).min(work.right - full_w).max(work.left))
    } else {
        (1u8, (main_x - gap - sub_w).max(work.left))
    };
    MENU_FLYOUT.store(side, Ordering::Relaxed);
    window
        .set_size(LogicalSize::new(MENU_WIDTH + MENU_GAP + SUBMENU_WIDTH, old_h))
        .map_err(|e| e.to_string())?;
    window
        .set_position(PhysicalPosition::new(new_x, pos.y))
        .map_err(|e| e.to_string())?;
    Ok(if side == 1 { "left" } else { "right" }.to_string())
}

pub fn setup_menu_events(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("taskbar-menu") {
        let handle = app.clone();
        window.on_window_event(move |event| {
            if let tauri::WindowEvent::Focused(false) = event {
                if MENU_OPEN.load(Ordering::Relaxed) {
                    close_menu(&handle);
                }
            }
        });
    }
}

pub fn close_menu(app: &AppHandle) {
    MENU_OPEN.store(false, Ordering::Relaxed);
    if let Some(window) = app.get_webview_window("taskbar-menu") {
        let _ = window.hide();
    }
}

/// 处理任务栏歌词条右键菜单。
pub fn on_menu_event(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    let prev_source = state.settings_snapshot().lyric_source;
    let patch = match id {
        "taskbar_recognize" => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = super::recognize_once(&handle).await;
            });
            return;
        }
        "taskbar_toggle_playback" => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let st = handle.state::<AppState>();
                if let Some(now) = st.media_now_playing() {
                    if crate::media::toggle_playback(&now).is_ok() {
                        std::thread::sleep(std::time::Duration::from_millis(150));
                        let playback = st.poll_media().await;
                        let _ = handle.emit("media-state", playback);
                        desk::emit(&handle);
                    }
                }
            });
            return;
        }
        "taskbar_source_recognize" => json!({ "lyric_source": "recognize" }),
        "taskbar_source_media" => json!({ "lyric_source": "media" }),
        "taskbar_source_auto" => json!({ "lyric_source": "auto" }),
        "taskbar_desk_toggle" => {
            let current = state.settings_snapshot().desk_lyrics;
            match state.patch_settings(&json!({ "desk_lyrics": !current })) {
                Ok(saved) => {
                    desk::apply_window(app);
                    super::tray::sync_menu(&saved);
                    desk::emit(app);
                    let _ = app.emit("settings-changed", &saved);
                }
                Err(e) => eprintln!("taskbar menu toggle desk failed: {e}"),
            }
            return;
        }
        "taskbar_style_glass" => json!({ "taskbar_style": "glass" }),
        "taskbar_style_ceramic" => json!({ "taskbar_style": "ceramic" }),
        "taskbar_icon_toggle" => {
            let current = state.settings_snapshot().taskbar_show_icon;
            json!({ "taskbar_show_icon": !current })
        }
        "taskbar_pos_left" => json!({ "taskbar_pos": "left" }),
        "taskbar_pos_center" => json!({ "taskbar_pos": "center" }),
        "taskbar_pos_before_icons" => json!({ "taskbar_pos": "before_icons" }),
        "taskbar_pos_after_icons" => json!({ "taskbar_pos": "after_icons" }),
        "taskbar_pos_right" => json!({ "taskbar_pos": "right" }),
        "taskbar_hide" => json!({ "taskbar_lyrics": false }),
        "taskbar_quit" => {
            app.exit(0);
            return;
        }
        "taskbar_settings" => {
            super::tray::show_window(app);
            let _ = app.emit("open-settings-section", "taskbar");
            return;
        }
        _ => return,
    };
    match state.patch_settings(&patch) {
        Ok(saved) => {
            apply_window(app);
            if prev_source != saved.lyric_source {
                super::on_lyric_source_updated(app, &saved.lyric_source);
            }
            desk::emit(app);
            let _ = app.emit("settings-changed", &saved);
        }
        Err(e) => eprintln!("taskbar menu failed: {e}"),
    }
}

pub fn hide_window(window: &WebviewWindow) {
    let _ = window.hide();
    if let Ok(mut last) = LAST_GEOM.lock() {
        *last = None;
    }
    if let Ok(mut sig) = BAR_SIG.lock() {
        *sig = None;
    }
    let _ = SW_HIDE;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capsule_height_fits_taskbar_thickness() {
        // 150% 缩放、48 DIP 厚度：最大档 40 可完整放下
        assert_eq!(clamp_capsule_height(40.0, 48.0), 40.0);
        // 厚度只有 36 DIP 时缩到 34
        assert_eq!(clamp_capsule_height(44.0, 36.0), 34.0);
        // 最小档 24 不被压缩
        assert_eq!(clamp_capsule_height(24.0, 32.0), 24.0);
        // 非法值回退默认 32
        assert_eq!(clamp_capsule_height(f64::NAN, 48.0), 32.0);
    }

    #[test]
    fn capsule_y_centers_in_visible_taskbar_panel() {
        let bar = RECT { left: 0, top: 2088, right: 3840, bottom: 2160 };
        // 150% 缩放：顶部 2px 边框，48px 高胶囊在 70px 可见面板内上下各留 11px
        let y = capsule_y(bar, 48, 1.5);
        assert_eq!(y, 2101);
        assert_eq!(y - (bar.top + 2), bar.bottom - (y + 48));
        // 100% 缩放：顶部 1px 边框，任务栏 48px、胶囊 32px
        assert_eq!(capsule_y(RECT { left: 0, top: 0, right: 1920, bottom: 48 }, 32, 1.0), 8);
    }

    #[test]
    fn capsule_y_aligns_to_icon_center_line_and_clamps() {
        let bar = RECT { left: 0, top: 2088, right: 3840, bottom: 2160 };
        // center 模式忽略图标中线
        assert_eq!(capsule_y_aligned(bar, 48, 1.5, "center", Some(2120)), 2101);
        // icons 模式按图标中线 2122 居中：2122 - 24 = 2098
        assert_eq!(capsule_y_aligned(bar, 48, 1.5, "icons", Some(2122)), 2098);
        // 图标中线缺失时回退到可见面板居中
        assert_eq!(capsule_y_aligned(bar, 48, 1.5, "icons", None), 2101);
        // 图标中线过于靠上时钳制在顶部边框之下（2088 + 2 = 2090）
        assert_eq!(capsule_y_aligned(bar, 48, 1.5, "icons", Some(2095)), 2090);
    }

    #[test]
    fn capsule_width_respects_gap_cap() {
        assert_eq!(clamp_capsule_width(640.0, 1000.0), 640.0);
        assert_eq!(clamp_capsule_width(640.0, 300.0), 300.0);
        // 最大空隙太小时保底 160（由 place_in_gaps 兜底）
        assert_eq!(clamp_capsule_width(640.0, 80.0), 160.0);
        assert_eq!(clamp_capsule_width(280.0, 400.0), 280.0);
        assert_eq!(clamp_capsule_width(f64::NAN, 400.0), 240.0);
    }

    #[test]
    fn custom_ratio_maps_to_travel_range() {
        // 任务栏 0..1920，胶囊 340，左右各留 8 → 可移动行程 1564
        assert_eq!(custom_x(0, 1920, 340, 8, 0.0), 8);
        assert_eq!(custom_x(0, 1920, 340, 8, 1.0), 1572);
        assert_eq!(custom_x(0, 1920, 340, 8, 0.5), 790);
        // 超界与非法比例被收敛
        assert_eq!(custom_x(0, 1920, 340, 8, 2.0), 1572);
        assert_eq!(custom_x(0, 1920, 340, 8, -1.0), 8);
        assert_eq!(custom_x(0, 1920, 340, 8, f64::NAN), 790);
        // 胶囊比任务栏还宽时不出现负坐标
        assert_eq!(custom_x(0, 300, 340, 8, 0.5), 8);
    }

    #[test]
    fn preferred_gap_stays_on_selected_side() {
        // 左侧空隙 100..360（可用 244），图标区 360..900，右侧空隙 900..1500（可用 584）
        let gaps = vec![(100, 360), (900, 1500)];
        let apps = Some((360, 900));
        // 选 before_icons 时锁定左侧空隙，不会因右侧更宽就跨屏跳去右侧
        assert_eq!(pick_preferred_gap(&gaps, apps, "before_icons", 1.0, 8), Some((100, 360)));
        assert_eq!(pick_preferred_gap(&gaps, apps, "after_icons", 1.0, 8), Some((900, 1500)));
        assert_eq!(pick_preferred_gap(&gaps, apps, "left", 1.0, 8), Some((100, 360)));
        assert_eq!(pick_preferred_gap(&gaps, apps, "right", 1.0, 8), Some((900, 1500)));
        // 左侧太窄放不下最小胶囊（<176）时返回 None，交由全局兜底
        assert_eq!(pick_preferred_gap(&[(100, 220), (900, 1500)], apps, "before_icons", 1.0, 8), None);
    }
}