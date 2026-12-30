//! 外部播放器媒体源：统一读取当前播放状态，并复用现有歌词服务匹配歌词。

mod netease_log;
mod smtc;

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use reqwest::Client;
use serde::Serialize;
use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP, VK_MEDIA_PLAY_PAUSE};

use crate::lyrics::{LyricResult, LyricsService};
use crate::recognize::Match;
use crate::settings::Settings;

/// 当前播放的媒体信息，与具体播放器无关。
#[derive(Debug, Clone, Serialize)]
pub struct NowPlaying {
    /// Windows 媒体会话的源应用标识。
    pub app_id: String,
    /// 归一化后的客户端标识，例如 qqmusic、netease、cloudy。
    pub client: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub position_ms: i64,
    pub playing: bool,
    /// 播放器通过媒体属性附加的网易云歌曲 id（InfLink-rs 等插件提供）。
    pub ncm_id: Option<String>,
    /// 播放器是否上报了可用的时间轴；没有时只能依赖外部计时。
    pub timeline_available: bool,
}

/// 按当前配置读取系统媒体会话与网易云本地播放状态。
pub struct MediaService {
    cached: Mutex<Option<CachedMedia>>,
    netease_log: Mutex<netease_log::NeteaseLogReader>,
}

struct CachedMedia {
    key: String,
    playback: MediaPlayback,
}

/// 当前外部播放器的曲目、歌词与歌词时钟锚点。
#[derive(Debug, Clone, Serialize)]
pub struct MediaPlayback {
    pub now_playing: NowPlaying,
    pub lyrics: Option<LyricResult>,
    /// 采样时刻的墙钟毫秒数，配合 now_playing.position_ms 推算当前播放位置。
    pub anchor_wall_ms: i64,
    /// 由歌词匹配到的封面提取的主色。
    pub cover_color: Option<[u8; 3]>,
    /// 系统媒体会话提供的封面（data URL），歌词源没有封面时兜底。
    pub thumbnail_url: Option<String>,
}

impl MediaPlayback {
    /// 曲目、歌词或播放状态发生变化时改变签名；位置变化不改变签名。
    pub fn signature(&self) -> String {
        let lyric_sig = self
            .lyrics
            .as_ref()
            .map(|l| format!("{}:{}:{}:{}", l.source, l.lines.len(), l.has_trans, l.has_roman))
            .unwrap_or_default();
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.now_playing.app_id,
            self.now_playing.client,
            self.now_playing.title,
            self.now_playing.artist,
            self.now_playing.album.as_deref().unwrap_or(""),
            self.now_playing.duration_ms.unwrap_or(0),
            self.now_playing.playing,
            self.now_playing.timeline_available,
            self.now_playing.ncm_id.as_deref().unwrap_or(""),
            lyric_sig
        )
    }
}

impl MediaService {
    pub fn new() -> Self {
        Self {
            cached: Mutex::new(None),
            netease_log: Mutex::new(netease_log::NeteaseLogReader::new()),
        }
    }

    pub fn sessions(&self) -> Vec<NowPlaying> {
        let mut sessions = smtc::list_sessions();
        if let Some(ncm) = self.netease_log_snapshot() {
            sessions.retain(|s| s.client != "netease");
            sessions.push(ncm);
        }
        sessions
    }

    pub fn snapshot(&self) -> Option<NowPlaying> {
        // 浏览器视频页面也会注册 SMTC 会话，自动选源时忽略，避免抢占音乐播放器。
        let system = smtc::snapshot().filter(|s| s.client != "browser");
        let netease = self.netease_log_snapshot();
        match (system, netease) {
            (Some(s), Some(n)) => {
                if s.client == "netease" {
                    Some(n)
                } else if s.playing {
                    Some(s)
                } else if n.playing {
                    Some(n)
                } else {
                    Some(s)
                }
            }
            (Some(s), None) => Some(s),
            (None, Some(n)) => Some(n),
            (None, None) => None,
        }
    }

    fn netease_log_snapshot(&self) -> Option<NowPlaying> {
        self.netease_log.lock().ok().and_then(|mut reader| reader.snapshot())
    }

    /// 读取指定曲目在系统媒体会话里的封面并转成 data URL。
    pub fn thumbnail_for(&self, now: &NowPlaying) -> Option<String> {
        smtc::thumbnail_for(&now.app_id, &now.title, &now.artist)
            .and_then(|bytes| encode_thumbnail(&bytes))
    }

    /// 读取当前会话；同一曲目复用已匹配歌词，曲目变化时重新匹配。
    pub async fn poll(&self, lyrics: &LyricsService, client: &Client, settings: &Settings) -> Option<MediaPlayback> {
        let now = self.snapshot()?;
        let key = track_key(&now);
        let anchor_wall_ms = now_wall_ms();

        if let Ok(mut guard) = self.cached.lock() {
            if let Some(cached) = guard.as_mut() {
                if cached.key == key {
                    cached.playback.now_playing = now.clone();
                    cached.playback.anchor_wall_ms = anchor_wall_ms;
                    return Some(cached.playback.clone());
                }
            }
            *guard = None;
        }

        let matched = to_match(&now);
        let fetched = lyrics.fetch(client, settings, &matched).await;
        let thumbnail_url = self.thumbnail_for(&now);
        let playback = MediaPlayback {
            now_playing: now,
            lyrics: fetched,
            anchor_wall_ms,
            cover_color: None,
            thumbnail_url,
        };
        if let Ok(mut guard) = self.cached.lock() {
            *guard = Some(CachedMedia {
                key,
                playback: playback.clone(),
            });
        }
        Some(playback)
    }

    pub fn current(&self) -> Option<MediaPlayback> {
        self.cached.lock().ok().and_then(|g| g.as_ref().map(|c| c.playback.clone()))
    }

    /// 把已提取的封面主色写回当前缓存曲目。
    pub fn set_cover_color(&self, cover_url: &str, color: Option<[u8; 3]>) {
        if let Ok(mut guard) = self.cached.lock() {
            if let Some(cached) = guard.as_mut() {
                let cached = &mut cached.playback;
                let current_cover = cached
                    .lyrics
                    .as_ref()
                    .and_then(|l| l.cover_url.as_deref())
                    .or(cached.thumbnail_url.as_deref());
                if current_cover == Some(cover_url) {
                    cached.cover_color = color;
                }
            }
        }
    }
}

impl Default for MediaService {
    fn default() -> Self {
        Self::new()
    }
}

/// 切换当前外部播放器的播放/暂停状态；SMTC 不可用时退回系统媒体播放键。
pub fn toggle_playback(now: &NowPlaying) -> Result<(), String> {
    if smtc::toggle_session(&now.app_id, &now.title, &now.artist) {
        return Ok(());
    }
    send_media_key();
    Ok(())
}

fn send_media_key() {
    unsafe {
        keybd_event(VK_MEDIA_PLAY_PAUSE.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_MEDIA_PLAY_PAUSE.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
}

pub fn track_key(now: &NowPlaying) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        now.app_id,
        now.ncm_id.as_deref().unwrap_or(""),
        now.title,
        now.artist,
        now.album.as_deref().unwrap_or(""),
        now.duration_ms.unwrap_or(0)
    )
}

fn now_wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn encode_thumbnail(bytes: &[u8]) -> Option<String> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = img.thumbnail(256, 256);
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80);
    encoder.encode_image(&small).ok()?;
    Some(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(jpeg)
    ))
}

/// 把外部播放器的曲目信息转换成歌词服务使用的匹配对象。
pub fn to_match(now: &NowPlaying) -> Match {
    let is_netease = now.client == "netease";
    let provider = if is_netease && now.ncm_id.is_some() {
        "netease".to_string()
    } else {
        "smtc".to_string()
    };
    let track_id = if provider == "netease" {
        now.ncm_id.clone().unwrap_or_default()
    } else {
        format!("{}|{}", now.artist.trim(), now.title.trim())
    };
    Match {
        provider,
        track_id,
        title: now.title.clone(),
        artist: now.artist.clone(),
        album: now.album.clone(),
        cover_url: None,
        duration_ms: now.duration_ms,
        play_offset_ms: None,
        score: None,
    }
}

/// 根据应用标识推断播放器客户端类型。
pub fn classify_client(app_id: &str) -> &'static str {
    let id = app_id.to_lowercase();
    if id.contains("cloudmusic") || id.contains("netease") || id.contains(".163.") {
        "netease"
    } else if id.contains("qqmusic") {
        "qqmusic"
    } else if id.contains("cloudy") {
        "cloudy"
    } else if id.contains("spotify") {
        "spotify"
    } else if id.contains("sodamusic") || id.contains("qishui") {
        "soda"
    } else if id.contains("salt") {
        "salt"
    } else if id.contains("kugou") {
        "kugou"
    } else if id.contains("kuwo") {
        "kuwo"
    } else if id.contains("itunes") || id.contains("applemusic") || id.contains("apple.music") {
        "apple_music"
    } else if id.contains("foobar") {
        "foobar2000"
    } else if id.contains("potplayer") {
        "potplayer"
    } else if id.contains("musicbee") {
        "musicbee"
    } else if id.contains("chrome") || id.contains("msedge") || id.contains("firefox") || id.contains("brave") {
        "browser"
    } else {
        "other"
    }
}

/// 从媒体属性附加的 Genres 中寻找网易云歌曲 id。
pub fn find_ncm_id(genres: &[String]) -> Option<String> {
    for genre in genres {
        let upper = genre.trim().to_ascii_uppercase();
        let rest = upper.strip_prefix("NCM-").or_else(|| upper.strip_prefix("NCM:"));
        if let Some(id) = rest {
            let id = id.trim();
            if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
                return Some(id.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(client: &str, ncm_id: Option<&str>) -> NowPlaying {
        NowPlaying {
            app_id: "test.exe".into(),
            client: client.into(),
            title: "晴天".into(),
            artist: "周杰伦".into(),
            album: Some("叶惠美".into()),
            duration_ms: Some(269_000),
            position_ms: 12_000,
            playing: true,
            ncm_id: ncm_id.map(str::to_string),
            timeline_available: true,
        }
    }

    #[test]
    fn classifies_known_players() {
        assert_eq!(classify_client("CloudMusic.exe"), "netease");
        assert_eq!(classify_client("QQMusic.exe"), "qqmusic");
        assert_eq!(classify_client("Cloudy.exe"), "cloudy");
        assert_eq!(classify_client("Spotify.exe"), "spotify");
        assert_eq!(classify_client("Salt Player.exe"), "salt");
        assert_eq!(classify_client("chrome.exe"), "browser");
        assert_eq!(classify_client("unknown.exe"), "other");
    }

    #[test]
    fn finds_ncm_id_from_genres() {
        assert_eq!(find_ncm_id(&["NCM-123456".into()]), Some("123456".into()));
        assert_eq!(find_ncm_id(&["Pop".into(), "ncm: 9988".into()]), Some("9988".into()));
        assert_eq!(find_ncm_id(&["Pop".into()]), None);
    }

    #[test]
    fn netease_with_ncm_id_uses_direct_provider() {
        let m = to_match(&sample("netease", Some("123456")));
        assert_eq!(m.provider, "netease");
        assert_eq!(m.track_id, "123456");
        assert_eq!(m.title, "晴天");
    }

    #[test]
    fn other_clients_use_search_key() {
        let m = to_match(&sample("qqmusic", None));
        assert_eq!(m.provider, "smtc");
        assert_eq!(m.track_id, "周杰伦|晴天");
    }

    #[test]
    fn playback_signature_ignores_position_but_tracks_play_state() {
        let playback = MediaPlayback {
            now_playing: sample("qqmusic", None),
            lyrics: None,
            anchor_wall_ms: 1,
            cover_color: None,
            thumbnail_url: None,
        };
        let base = playback.signature();
        let mut moved = playback.clone();
        moved.now_playing.position_ms += 5000;
        moved.anchor_wall_ms = 99;
        assert_eq!(base, moved.signature());
        moved.now_playing.playing = false;
        assert_ne!(base, moved.signature());
    }
}