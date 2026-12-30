//! 前端可调用的 Tauri 命令。

use serde_json::Value;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use super::desk::{self, DeskState};
use super::taskbar;
use super::hotkey;
use super::state::{AppState, RecognizeOutcome, StatusInfo};
use crate::capture::devices::OutputDevice;
use crate::media::{MediaPlayback, NowPlaying};
use crate::settings::Settings;

#[tauri::command]
pub fn list_devices(state: State<'_, AppState>) -> Vec<OutputDevice> {
    state.list_devices()
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings_snapshot()
}

#[tauri::command]
pub fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<Settings, String> {
    let prev_source = state.settings_snapshot().lyric_source;
    let saved = state.save_settings(settings)?;
    desk::apply_window(&app);
    taskbar::apply_window(&app);
    super::tray::sync_menu(&saved);
    hotkey::update(&saved.hotkey);
    if prev_source != saved.lyric_source {
        super::on_lyric_source_updated(&app, &saved.lyric_source);
    }
    desk::emit(&app);
    let _ = app.emit("settings-changed", &saved);
    Ok(saved)
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> StatusInfo {
    state.status()
}

#[tauri::command]
pub async fn recognize_now(app: AppHandle) -> Result<RecognizeOutcome, String> {
    super::log_line("recognize trigger source=manual");
    Ok(super::recognize_once(&app).await)
}

#[tauri::command]
pub fn get_last_outcome(state: State<'_, AppState>) -> Option<RecognizeOutcome> {
    state.last_outcome()
}

#[tauri::command]
pub fn retry_capture(state: State<'_, AppState>) -> Result<StatusInfo, String> {
    let device = state.settings_snapshot().device;
    state.start_capture(&device)?;
    Ok(state.status())
}

#[tauri::command]
pub fn get_desk_state(state: State<'_, AppState>) -> DeskState {
    desk::snapshot_public(&state)
}

#[tauri::command]
pub fn media_sessions(state: State<'_, AppState>) -> Vec<NowPlaying> {
    state.media_sessions()
}

#[tauri::command]
pub fn media_now_playing(state: State<'_, AppState>) -> Option<NowPlaying> {
    state.media_now_playing()
}

#[tauri::command]
pub async fn media_lyrics(state: State<'_, AppState>) -> Result<Option<crate::lyrics::LyricResult>, String> {
    Ok(state.media_lyrics().await)
}

#[tauri::command]
pub fn media_state(state: State<'_, AppState>) -> Option<MediaPlayback> {
    state.media_state()
}

#[tauri::command]
pub async fn toggle_playback(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let now = state.media_now_playing().ok_or_else(|| "没有可控制的外部播放器".to_string())?;
    crate::media::toggle_playback(&now)?;
    std::thread::sleep(std::time::Duration::from_millis(150));
    let playback = state.poll_media().await;
    let _ = app.emit("media-state", playback);
    desk::emit(&app);
    Ok(())
}

#[tauri::command]
pub fn patch_desk_settings(app: AppHandle, state: State<'_, AppState>, patch: Value) -> Result<DeskState, String> {
    let prev_source = state.settings_snapshot().lyric_source;
    let saved = state.patch_settings(&patch)?;
    desk::apply_window(&app);
    taskbar::apply_window(&app);
    super::tray::sync_menu(&saved);
    hotkey::update(&saved.hotkey);
    if prev_source != saved.lyric_source {
        super::on_lyric_source_updated(&app, &saved.lyric_source);
    }
    desk::emit(&app);
    let _ = app.emit("settings-changed", &saved);
    Ok(desk::snapshot(&state))
}

#[tauri::command]
pub fn desk_resize(app: AppHandle, width: f64, height: f64) -> Result<(), String> {
    desk::resize_window(&app, width, height)
}

#[tauri::command]
pub fn save_desk_position(app: AppHandle) -> Result<(), String> {
    desk::save_position(&app)
}

#[tauri::command]
pub fn reset_desk_position(app: AppHandle) -> Result<(), String> {
    desk::reset_position(&app)
}

#[tauri::command]
pub fn desk_start_drag(window: WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn taskbar_menu(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    taskbar::show_menu(&app, &window)
}

#[tauri::command]
pub fn taskbar_menu_action(app: AppHandle, id: String) -> Result<(), String> {
    taskbar::close_menu(&app);
    taskbar::on_menu_event(&app, &id);
    Ok(())
}

#[tauri::command]
pub fn taskbar_menu_close(app: AppHandle) -> Result<(), String> {
    taskbar::close_menu(&app);
    Ok(())
}

#[tauri::command]
pub fn taskbar_menu_resize(app: AppHandle, height: f64) -> Result<(), String> {
    taskbar::resize_menu(&app, height)
}

#[tauri::command]
pub fn taskbar_menu_flyout(app: AppHandle, open: bool) -> Result<String, String> {
    taskbar::set_menu_flyout(&app, open)
}

#[tauri::command]
pub fn show_settings_window(app: AppHandle, section: Option<String>) {
    super::tray::show_window(&app);
    if let Some(section) = section {
        let _ = app.emit("open-settings-section", section);
    }
}

#[tauri::command]
pub fn open_github() -> Result<(), String> {
    open_external_url("https://github.com/5hmtty/InlayLyric")
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://github.com/5hmtty/InlayLyric/") {
        return Err("不支持打开该链接".into());
    }
    open_external_url(&url)
}

fn open_external_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("打开链接失败: {e}"))
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("当前平台暂不支持打开浏览器".into())
    }
}

#[tauri::command]
pub async fn check_update() -> Result<crate::update::UpdateInfo, String> {
    crate::update::check_latest().await
}

#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}