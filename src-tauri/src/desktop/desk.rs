//! 桌面歌词窗口状态与窗口控制。

use serde::Serialize;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition};

use super::state::AppState;
use crate::lyrics::Line;
use crate::media::MediaPlayback;
use crate::settings::Settings;

/// 当前正在展示的歌曲与歌词时钟。
#[derive(Debug, Clone, Serialize)]
pub struct ActiveLyric {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub cover_color: Option<[u8; 3]>,
    pub duration_ms: Option<i64>,
    pub lines: Vec<Line>,
    pub anchor_offset_ms: i64,
    pub anchor_wall_ms: i64,
    /// 暂停时界面不再随墙钟推进进度。
    pub playing: bool,
    /// 当前歌词来源：recognize（听歌识别）或 media（外部播放器）。
    pub source: String,
    pub has_trans: bool,
    pub has_roman: bool,
}

impl ActiveLyric {
    /// 把外部播放器快照转换成界面通用的歌词结构。
    pub fn from_media(playback: &MediaPlayback) -> Self {
        let now = &playback.now_playing;
        Self {
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album.clone(),
            cover_url: playback
                .lyrics
                .as_ref()
                .and_then(|l| l.cover_url.clone())
                .or_else(|| playback.thumbnail_url.clone()),
            cover_color: playback.cover_color,
            duration_ms: now.duration_ms,
            lines: playback.lyrics.as_ref().map(|l| l.lines.clone()).unwrap_or_default(),
            anchor_offset_ms: now.position_ms,
            anchor_wall_ms: playback.anchor_wall_ms,
            playing: now.playing,
            source: "media".into(),
            has_trans: playback.lyrics.as_ref().map(|l| l.has_trans).unwrap_or(false),
            has_roman: playback.lyrics.as_ref().map(|l| l.has_roman).unwrap_or(false),
        }
    }
}

/// 桌面歌词窗口获取的完整状态。
#[derive(Debug, Clone, Serialize)]
pub struct DeskState {
    pub settings: Settings,
    pub active: Option<ActiveLyric>,
}

/// 按歌词来源设置挑选当前要展示的曲目。
pub fn choose_active(
    recognized: Option<ActiveLyric>,
    media: Option<ActiveLyric>,
    source: &str,
) -> Option<ActiveLyric> {
    match source {
        "media" => media,
        "auto" => match media {
            Some(m) if m.playing => Some(m),
            Some(m) => recognized.or(Some(m)),
            None => recognized,
        },
        _ => recognized,
    }
}

/// 收集当前设置与歌词状态（含完整配置，供设置窗口使用）。
pub fn snapshot(state: &AppState) -> DeskState {
    DeskState {
        settings: state.settings_snapshot(),
        active: state.active_lyric(),
    }
}

/// 收集脱敏后的设置与歌词状态（去除 API 凭据，供浮窗与广播使用）。
pub fn snapshot_public(state: &AppState) -> DeskState {
    DeskState {
        settings: state.settings_snapshot().redacted(),
        active: state.active_lyric(),
    }
}

/// 向所有窗口广播桌面歌词状态（脱敏）。
pub fn emit(app: &AppHandle) {
    let state = app.state::<AppState>();
    let payload = snapshot_public(&state);
    let _ = app.emit("desk-state", payload);
}

/// 检查逻辑坐标是否落在任意可用显示器可见范围内。
fn position_on_any_monitor(window: &tauri::WebviewWindow, x: f64, y: f64) -> bool {
    let Ok(monitors) = window.available_monitors() else {
        return true;
    };
    if monitors.is_empty() {
        return true;
    }
    monitors.iter().any(|m| {
        let s = m.scale_factor();
        let left = m.position().x as f64 / s;
        let top = m.position().y as f64 / s;
        let right = left + m.size().width as f64 / s;
        let bottom = top + m.size().height as f64 / s;
        x >= left - 120.0 && x <= right - 40.0 && y >= top - 40.0 && y <= bottom - 30.0
    })
}

/// 根据设置显示/隐藏桌面歌词窗口，并同步鼠标穿透。
pub fn apply_window(app: &AppHandle) {
    let state = app.state::<AppState>();
    let settings = state.settings_snapshot();
    let Some(window) = app.get_webview_window("desk") else {
        return;
    };
    if settings.desk_lyrics {
        let visible = window.is_visible().unwrap_or(false);
        let minimized = window.is_minimized().unwrap_or(false);
        if !visible || minimized {
            if minimized {
                let _ = window.unminimize();
            }
            let (dx, dy) = (settings.desk_x as f64, settings.desk_y as f64);
            if (settings.desk_x != 0 || settings.desk_y != 0) && position_on_any_monitor(&window, dx, dy) {
                let _ = window.set_position(LogicalPosition::new(dx, dy));
            } else {
                place_default(&window);
            }
            let _ = window.show();
        }
        let _ = window.set_always_on_top(true);
        let _ = window.set_ignore_cursor_events(settings.desk_locked);
    } else {
        let _ = window.hide();
    }
}

fn place_default(window: &tauri::WebviewWindow) {
    let monitor = window.primary_monitor().ok().flatten();
    let scale = monitor
        .as_ref()
        .map(|m| m.scale_factor())
        .unwrap_or_else(|| window.scale_factor().unwrap_or(1.0));
    let (sw, sh) = match monitor {
        Some(m) => (m.size().width as f64 / scale, m.size().height as f64 / scale),
        None => (1920.0, 1080.0),
    };
    let (w, h) = window
        .outer_size()
        .map(|s| (s.width as f64 / scale, s.height as f64 / scale))
        .unwrap_or((420.0, 180.0));
    let x = ((sw - w) / 2.0).max(0.0);
    let y = (sh - h - 96.0).max(0.0);
    let _ = window.set_position(LogicalPosition::new(x.round(), y.round()));
}

/// 调整桌面歌词窗口大小：底边固定，左右对齐时固定对应侧边，居中对齐时保持中心不变。
pub fn resize_window(app: &AppHandle, width: f64, height: f64) -> Result<(), String> {
    let window = app.get_webview_window("desk").ok_or_else(|| "桌面歌词窗口不存在".to_string())?;
    let align = app.state::<AppState>().settings_snapshot().desk_align;
    let scale = window.scale_factor().unwrap_or(1.0);
    let old_pos = window.outer_position().ok();
    let old_size = window.outer_size().ok();
    let w = width.clamp(220.0, 1200.0);
    let h = height.clamp(60.0, 900.0);
    window.set_size(LogicalSize::new(w, h)).map_err(|e| e.to_string())?;
    if let (Some(pos), Some(size)) = (old_pos, old_size) {
        let new_w = w * scale;
        let new_h = h * scale;
        let dx = match align.as_str() {
            "left" => 0.0,
            "right" => size.width as f64 - new_w,
            _ => (size.width as f64 - new_w) / 2.0,
        };
        let dy = (size.height as f64 - new_h).round() as i32;
        let _ = window.set_position(PhysicalPosition::new(pos.x + dx.round() as i32, pos.y + dy));
    }
    Ok(())
}

/// 把窗口当前位置按逻辑像素写入设置。
pub fn save_position(app: &AppHandle) -> Result<(), String> {
    let window = app.get_webview_window("desk").ok_or_else(|| "桌面歌词窗口不存在".to_string())?;
    let pos = window.outer_position().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let x = (pos.x as f64 / scale).round() as i32;
    let y = (pos.y as f64 / scale).round() as i32;
    let state = app.state::<AppState>();
    let saved = state.set_desk_position(x, y)?;
    let _ = app.emit("settings-changed", saved);
    Ok(())
}

/// 清空保存的位置并回到默认的屏幕底部居中。
pub fn reset_position(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let saved = state.patch_settings(&serde_json::json!({ "desk_x": 0, "desk_y": 0 }))?;
    if let Some(window) = app.get_webview_window("desk") {
        place_default(&window);
    }
    let _ = app.emit("settings-changed", saved);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{choose_active, ActiveLyric};

    fn lyric(title: &str, playing: bool) -> ActiveLyric {
        ActiveLyric {
            title: title.into(),
            artist: String::new(),
            album: None,
            cover_url: None,
            cover_color: None,
            duration_ms: None,
            lines: vec![],
            anchor_offset_ms: 0,
            anchor_wall_ms: 0,
            playing,
            source: "recognize".into(),
            has_trans: false,
            has_roman: false,
        }
    }

    #[test]
    fn source_selection_prefers_playing_media_in_auto() {
        let recognized = lyric("recognize", true);
        let playing = lyric("media", true);
        let paused = lyric("paused", false);

        assert_eq!(choose_active(Some(recognized.clone()), Some(playing), "auto").unwrap().title, "media");
        assert_eq!(choose_active(Some(recognized.clone()), Some(paused.clone()), "auto").unwrap().title, "recognize");
        assert_eq!(choose_active(None, Some(paused.clone()), "auto").unwrap().title, "paused");
        assert_eq!(choose_active(Some(recognized.clone()), Some(paused), "media").unwrap().title, "paused");
        assert_eq!(choose_active(Some(recognized.clone()), None, "recognize").unwrap().title, "recognize");
        assert!(choose_active(None, None, "auto").is_none());
    }
}