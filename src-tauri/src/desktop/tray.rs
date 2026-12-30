//! 系统托盘与窗口显隐。

use std::sync::OnceLock;

use serde_json::json;
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Emitter, Manager, WindowEvent};

use super::desk;
use super::state::AppState;
use super::taskbar;
use crate::settings::Settings;

struct TrayItems {
    desk: CheckMenuItem<tauri::Wry>,
    lock: CheckMenuItem<tauri::Wry>,
}

static TRAY_ITEMS: OnceLock<TrayItems> = OnceLock::new();

/// 同步系统托盘里的勾选状态（设置页或任务栏右键修改后调用）。
pub fn sync_menu(settings: &Settings) {
    if let Some(items) = TRAY_ITEMS.get() {
        let _ = items.desk.set_checked(settings.desk_lyrics);
        let _ = items.lock.set_checked(settings.desk_locked);
    }
}

/// 处理弹窗菜单事件：任务栏歌词条菜单。
pub fn handle_app_menu(app: &AppHandle, id: &str) {
    if id.starts_with("taskbar_") {
        taskbar::on_menu_event(app, id);
    }
}

/// 显示并聚焦设置窗口。
pub fn show_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

/// 创建托盘并接管主窗关闭事件。
pub fn setup(app: &mut App) -> tauri::Result<()> {
    let settings = app.state::<AppState>().settings_snapshot();
    let show = MenuItem::with_id(app, "show", "显示设置", true, None::<&str>)?;
    let recognize = MenuItem::with_id(app, "recognize", "立即识别", true, None::<&str>)?;
    let desk_toggle = CheckMenuItem::with_id(
        app,
        "toggle_desk",
        "显示桌面歌词",
        true,
        settings.desk_lyrics,
        None::<&str>,
    )?;
    let lock_toggle = CheckMenuItem::with_id(
        app,
        "toggle_lock",
        "锁定桌面歌词",
        true,
        settings.desk_locked,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &recognize, &desk_toggle, &lock_toggle, &quit])?;
    let desk_item = desk_toggle.clone();
    let lock_item = lock_toggle.clone();
    let _ = TRAY_ITEMS.set(TrayItems {
        desk: desk_toggle.clone(),
        lock: lock_toggle.clone(),
    });

    let icon = app.default_window_icon().cloned().ok_or_else(|| tauri::Error::AssetNotFound("icon".into()))?;
    TrayIconBuilder::new()
        .icon(icon)
        .tooltip("InlayLyric")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "show" => show_window(app),
            "recognize" => {
                show_window(app);
                super::log_line("recognize trigger source=tray");
                let app_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _outcome = super::recognize_once(&app_handle).await;
                });
            }
            "toggle_desk" => {
                let state = app.state::<AppState>();
                let next = !state.settings_snapshot().desk_lyrics;
                match state.patch_settings(&json!({ "desk_lyrics": next })) {
                    Ok(saved) => {
                        desk::apply_window(app);
                        desk::emit(app);
                        let _ = app.emit("settings-changed", &saved);
                        let _ = desk_item.set_checked(saved.desk_lyrics);
                    }
                    Err(e) => eprintln!("toggle desk lyrics failed: {e}"),
                }
            }
            "toggle_lock" => {
                let state = app.state::<AppState>();
                let next = !state.settings_snapshot().desk_locked;
                match state.patch_settings(&json!({ "desk_locked": next })) {
                    Ok(saved) => {
                        desk::apply_window(app);
                        desk::emit(app);
                        let _ = app.emit("settings-changed", &saved);
                        let _ = lock_item.set_checked(saved.desk_locked);
                    }
                    Err(e) => eprintln!("toggle desk lock failed: {e}"),
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;

    if let Some(window) = app.get_webview_window("settings") {
        let win = window.clone();
        window.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let _ = win.hide();
                api.prevent_close();
            }
        });
    }
    Ok(())
}