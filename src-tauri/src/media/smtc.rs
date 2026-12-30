//! Windows SMTC 媒体会话读取。

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use super::{classify_client, find_ncm_id, NowPlaying};

const WINDOWS_EPOCH_OFFSET_100NS: i64 = 116_444_736_000_000_000;

fn init_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn now_windows_ticks() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64 / 100 + WINDOWS_EPOCH_OFFSET_100NS)
        .unwrap_or(WINDOWS_EPOCH_OFFSET_100NS)
}

fn text(value: windows::core::Result<windows::core::HSTRING>) -> String {
    value.map(|s| s.to_string()).unwrap_or_default()
}

fn ticks_to_ms(ticks: i64) -> i64 {
    (ticks / 10_000).max(0)
}

fn read_timeline(session: &GlobalSystemMediaTransportControlsSession, playing: bool) -> (i64, Option<i64>, bool) {
    let Ok(timeline) = session.GetTimelineProperties() else {
        return (0, None, false);
    };
    let start = timeline.StartTime().map(|t| t.Duration).unwrap_or(0);
    let end = timeline.EndTime().map(|t| t.Duration).unwrap_or(0);
    let duration = if end > start { Some(ticks_to_ms(end - start)) } else { None };
    let base = timeline.Position().map(|t| t.Duration).unwrap_or(0);
    let last = timeline.LastUpdatedTime().map(|t| t.UniversalTime).unwrap_or(0);
    let elapsed = if playing && last > 0 {
        (now_windows_ticks() - last).clamp(0, 3_600 * 10_000_000)
    } else {
        0
    };
    let mut position = base + elapsed;
    if end > start {
        position = position.min(end);
    }
    let available = end > start && timeline.Position().is_ok();
    (ticks_to_ms(position), duration, available)
}

fn read_session(session: &GlobalSystemMediaTransportControlsSession) -> Option<NowPlaying> {
    let app_id = text(session.SourceAppUserModelId()).trim().to_string();
    let props = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let title = text(props.Title()).trim().to_string();
    if title.is_empty() {
        return None;
    }
    let artist = text(props.Artist()).trim().to_string();
    let album = text(props.AlbumTitle()).trim().to_string();
    let album = if album.is_empty() { None } else { Some(album) };

    let mut genres = Vec::new();
    if let Ok(list) = props.Genres() {
        if let Ok(size) = list.Size() {
            for i in 0..size {
                if let Ok(g) = list.GetAt(i) {
                    genres.push(g.to_string());
                }
            }
        }
    }
    let ncm_id = find_ncm_id(&genres);

    let playing = session
        .GetPlaybackInfo()
        .ok()
        .and_then(|p| p.PlaybackStatus().ok())
        .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);
    let (position_ms, duration_ms, timeline_available) = read_timeline(session, playing);

    Some(NowPlaying {
        client: classify_client(&app_id).to_string(),
        app_id,
        title,
        artist,
        album,
        duration_ms,
        position_ms,
        playing,
        ncm_id,
        timeline_available,
    })
}

/// 读取当前会话封面缩略图的原始字节。
fn read_thumbnail_bytes(props: &GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<Vec<u8>> {
    let reference = props.Thumbnail().ok()?;
    let stream = reference.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()? as usize;
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.get().ok()? as usize;
    if loaded == 0 {
        return None;
    }
    let mut bytes = vec![0u8; loaded];
    reader.ReadBytes(&mut bytes).ok()?;
    Some(bytes)
}

/// 按应用和曲目信息找到媒体会话并读取封面原始字节。
pub fn thumbnail_for(app_id: &str, title: &str, artist: &str) -> Option<Vec<u8>> {
    init_com();
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.get())
        .ok()?;
    let list = manager.GetSessions().ok()?;
    let size = list.Size().ok()?;
    for i in 0..size {
        let Ok(session) = list.GetAt(i) else { continue };
        let session_app = text(session.SourceAppUserModelId()).trim().to_string();
        if session_app != app_id {
            continue;
        }
        let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()) else {
            continue;
        };
        if text(props.Title()).trim() != title || text(props.Artist()).trim() != artist {
            continue;
        }
        return read_thumbnail_bytes(&props);
    }
    None
}

/// 列出当前所有带媒体信息的会话。
pub fn list_sessions() -> Vec<NowPlaying> {
    init_com();
    let Ok(manager) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.get()) else {
        return Vec::new();
    };
    let Ok(list) = manager.GetSessions() else {
        return Vec::new();
    };
    let Ok(size) = list.Size() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in 0..size {
        if let Ok(session) = list.GetAt(i) {
            if let Some(item) = read_session(&session) {
                out.push(item);
            }
        }
    }
    out
}

/// 找到对应的 SMTC 会话并切换播放/暂停。
pub fn toggle_session(app_id: &str, title: &str, artist: &str) -> bool {
    init_com();
    let Ok(manager) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.get()) else {
        return false;
    };
    let Ok(list) = manager.GetSessions() else {
        return false;
    };
    let Ok(size) = list.Size() else {
        return false;
    };
    for i in 0..size {
        let Ok(session) = list.GetAt(i) else { continue };
        let session_app = text(session.SourceAppUserModelId()).trim().to_string();
        if session_app != app_id {
            continue;
        }
        let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()) else {
            continue;
        };
        if text(props.Title()).trim() != title || text(props.Artist()).trim() != artist {
            continue;
        }
        if let Ok(operation) = session.TryTogglePlayPauseAsync() {
            if operation.get().unwrap_or(false) {
                return true;
            }
        }
    }
    false
}

/// 选取当前最可能正在播放的会话：优先正在播放的，其次系统当前会话，再退回首项。
pub fn snapshot() -> Option<NowPlaying> {
    init_com();
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.get())
        .ok()?;
    if let Ok(current) = manager.GetCurrentSession() {
        if let Some(item) = read_session(&current) {
            if item.playing {
                return Some(item);
            }
        }
    }
    let sessions = list_sessions();
    sessions
        .iter()
        .find(|s| s.playing)
        .cloned()
        .or_else(|| sessions.into_iter().next())
}