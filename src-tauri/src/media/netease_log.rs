//! 网易云音乐本地播放状态读取。
//!
//! 增量读取 `cloudmusic.elog`，解析歌曲 id、播放进度与暂停状态。
//! 日志事件格式解析思路参考 DeskLyric（独立 Rust 实现），见仓库 NOTICE.md。

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;
use serde_json::Value;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::NowPlaying;

const MAX_PRELOAD: u64 = 16 * 1024 * 1024;
const MAX_LINE: usize = 1024 * 1024;
const ENCODED_NEWLINE: u8 = 145;

/// 增量读取网易云日志并维护播放状态。
pub struct NeteaseLogReader {
    path: Option<PathBuf>,
    state: PlaybackState,
    offset: u64,
    prefix: Option<Vec<u8>>,
    creation: Option<SystemTime>,
    loaded: bool,
    partial: Vec<u8>,
    live_pids: Vec<u32>,
    last_process_check: Option<Instant>,
}

impl NeteaseLogReader {
    pub fn new() -> Self {
        Self {
            path: None,
            state: PlaybackState::default(),
            offset: 0,
            prefix: None,
            creation: None,
            loaded: false,
            partial: Vec::new(),
            live_pids: Vec::new(),
            last_process_check: None,
        }
    }

    /// 读取日志增量并返回当前歌曲的播放状态。
    pub fn snapshot(&mut self) -> Option<NowPlaying> {
        if self.path.is_none() {
            self.path = find_log_path();
        }
        let path = self.path.clone()?;
        if read_log(&path, self).is_none() {
            self.loaded = false;
            return None;
        }
        self.refresh_processes();
        let now_ticks = current_ticks();
        let snapshot = self.state.snapshot(now_ticks)?;
        if !self.live_pids.contains(&snapshot.process_id) {
            return None;
        }
        let duration_ms = snapshot.track.duration_ms.round() as i64;
        Some(NowPlaying {
            app_id: "cloudmusic.exe".into(),
            client: "netease".into(),
            title: snapshot.track.title.clone(),
            artist: snapshot.track.artist.clone(),
            album: None,
            duration_ms: (duration_ms > 0).then_some(duration_ms),
            position_ms: snapshot.position_ms.round() as i64,
            playing: snapshot.playing,
            ncm_id: Some(snapshot.track.id.clone()),
            timeline_available: true,
        })
    }

    fn refresh_processes(&mut self) {
        let stale = self
            .last_process_check
            .map(|at| at.elapsed() >= Duration::from_secs(1))
            .unwrap_or(true);
        if stale {
            self.live_pids = cloudmusic_pids();
            self.last_process_check = Some(Instant::now());
        }
    }

    fn reset_for_new_file(&mut self, length: u64, prefix: Vec<u8>, creation: SystemTime) {
        self.state = PlaybackState::default();
        self.partial.clear();
        self.offset = length.saturating_sub(MAX_PRELOAD);
        self.prefix = Some(prefix);
        self.creation = Some(creation);
        self.loaded = true;
    }

    fn ingest(&mut self, bytes: &[u8], now_ticks: i64) {
        for &byte in bytes {
            if byte == ENCODED_NEWLINE {
                if self.partial.len() <= MAX_LINE {
                    if let Some(event) = parse_line(&decode(&self.partial), now_ticks) {
                        self.state.apply(event);
                    }
                }
                self.partial.clear();
            } else {
                self.partial.push(byte);
                if self.partial.len() > MAX_LINE {
                    self.partial.clear();
                }
            }
        }
    }
}

impl Default for NeteaseLogReader {
    fn default() -> Self {
        Self::new()
    }
}

fn read_log(path: &PathBuf, reader: &mut NeteaseLogReader) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    let length = metadata.len();
    let creation = metadata.created().unwrap_or(SystemTime::UNIX_EPOCH);
    let prefix_len = length.min(128) as usize;
    let mut prefix = vec![0u8; prefix_len];
    if prefix_len > 0 {
        file.read_exact(&mut prefix).ok()?;
    }
    let prefix_changed = reader.prefix.as_ref().map_or(false, |old| {
        prefix.len() >= old.len() && prefix[..old.len()] != old[..]
    });
    let changed = !reader.loaded
        || length < reader.offset
        || reader.creation != Some(creation)
        || prefix_changed;
    if changed {
        reader.reset_for_new_file(length, prefix.clone(), creation);
    } else if let Some(old) = &reader.prefix {
        if prefix.len() > old.len() {
            reader.prefix = Some(prefix);
        }
    }

    file.seek(SeekFrom::Start(reader.offset)).ok()?;
    let mut buffer = vec![0u8; 64 * 1024];
    let now_ticks = current_ticks();
    while reader.offset < length {
        let want = ((length - reader.offset) as usize).min(buffer.len());
        let count = file.read(&mut buffer[..want]).ok()?;
        if count == 0 {
            break;
        }
        reader.ingest(&buffer[..count], now_ticks);
        reader.offset += count as u64;
    }
    Some(length)
}

fn find_log_path() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("LIVELYRIC_NETEASE_LOG") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let desktop = local.join("NetEase").join("CloudMusic").join("cloudmusic.elog");
    if desktop.is_file() {
        return Some(desktop);
    }
    let packages = local.join("Packages");
    let entries = fs::read_dir(packages).ok()?;
    for entry in entries.flatten() {
        let candidate = entry
            .path()
            .join("LocalCache")
            .join("Local")
            .join("NetEase")
            .join("CloudMusic")
            .join("cloudmusic.elog");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn decode(bytes: &[u8]) -> String {
    let table = decode_table();
    let decoded: Vec<u8> = bytes.iter().map(|&b| table[b as usize]).collect();
    String::from_utf8_lossy(&decoded).into_owned()
}

fn decode_table() -> &'static [u8; 256] {
    static TABLE: OnceLock<[u8; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u8; 256];
        for value in 0..256usize {
            let high = value >> 4;
            let low = value & 15;
            table[value] = (((high ^ ((low + 8) % 16)) * 16 + (value >> 6) * 4 + ((!high) & 3)) & 255) as u8;
        }
        table
    })
}

fn current_ticks() -> i64 {
    unsafe { GetTickCount64() as i64 }
}

fn cloudmusic_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return pids;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if name.eq_ignore_ascii_case("cloudmusic.exe") {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    pids
}

#[derive(Debug, Clone)]
struct TrackInfo {
    id: String,
    title: String,
    artist: String,
    duration_ms: f64,
}

impl TrackInfo {
    fn with_fallback(&self, known: Option<&TrackInfo>) -> TrackInfo {
        let Some(known) = known else {
            return self.clone();
        };
        TrackInfo {
            id: self.id.clone(),
            title: if self.title.is_empty() { known.title.clone() } else { self.title.clone() },
            artist: if self.artist.is_empty() { known.artist.clone() } else { self.artist.clone() },
            duration_ms: if self.duration_ms > 0.0 { self.duration_ms } else { known.duration_ms },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventKind {
    Metadata,
    PlayTrack,
    Loaded,
    Restore,
    Seek,
    Status,
    Exit,
}

#[derive(Debug)]
struct PlaybackEvent {
    kind: EventKind,
    ticks: i64,
    process_id: u32,
    track: Option<TrackInfo>,
    position_ms: f64,
    status: i32,
    exited_pid: Option<u32>,
}

#[derive(Debug, Clone)]
struct PlaybackSnapshot {
    track: TrackInfo,
    position_ms: f64,
    playing: bool,
    process_id: u32,
}

#[derive(Default)]
struct PlaybackState {
    known_tracks: HashMap<String, TrackInfo>,
    track: Option<TrackInfo>,
    position_ms: f64,
    anchor_ticks: i64,
    last_event_ticks: i64,
    playing: bool,
    waiting_for_load: bool,
    process_id: u32,
    last_play_ticks: Option<i64>,
    last_load_ticks: Option<i64>,
    pending_restore: Option<PendingRestore>,
}

#[derive(Clone)]
struct PendingRestore {
    id: String,
    position_ms: f64,
    status: i32,
    ticks: i64,
    process_id: u32,
}

impl PlaybackState {
    fn snapshot(&self, now_ticks: i64) -> Option<PlaybackSnapshot> {
        let track = self.track.as_ref()?;
        if track.title.trim().is_empty() {
            return None;
        }
        Some(PlaybackSnapshot {
            track: track.clone(),
            position_ms: self.position_at(now_ticks),
            playing: self.playing,
            process_id: self.process_id,
        })
    }

    fn apply(&mut self, event: PlaybackEvent) {
        if event.kind == EventKind::Metadata {
            self.remember(event.track);
            self.try_apply_pending_restore();
            return;
        }
        if event.kind == EventKind::Exit {
            let matches = event.exited_pid == Some(self.process_id)
                || (event.exited_pid.is_none() && event.process_id == self.process_id);
            if matches {
                *self = Self::default();
            }
            return;
        }
        if event.ticks + 1000 < self.last_event_ticks {
            return;
        }
        let ticks = event.ticks.max(self.last_event_ticks);
        match event.kind {
            EventKind::PlayTrack => self.apply_play_track(event, ticks),
            EventKind::Loaded => self.apply_loaded(event, ticks),
            EventKind::Restore => self.apply_restore(event, ticks),
            EventKind::Seek => {
                if self.track.is_some() {
                    self.position_ms = self.clamp_position(event.position_ms);
                    self.anchor_ticks = ticks;
                    self.process_id = event.process_id;
                }
            }
            EventKind::Status => {
                if self.track.is_some() && matches!(event.status, 1 | 2) {
                    self.position_ms = self.position_at(ticks);
                    self.anchor_ticks = ticks;
                    self.playing = event.status == 1;
                    self.process_id = event.process_id;
                }
            }
            EventKind::Metadata | EventKind::Exit => {}
        }
        self.last_event_ticks = ticks;
    }

    fn apply_play_track(&mut self, event: PlaybackEvent, ticks: i64) {
        self.pending_restore = None;
        let Some(track) = event.track else {
            return;
        };
        self.remember(Some(track.clone()));
        if self.last_play_ticks == Some(ticks)
            && self.track.as_ref().map(|t| t.id.as_str()) == Some(track.id.as_str())
        {
            return;
        }
        self.track = Some(track);
        self.position_ms = 0.0;
        self.anchor_ticks = ticks;
        self.playing = false;
        self.waiting_for_load = true;
        self.process_id = event.process_id;
        self.last_play_ticks = Some(ticks);
    }

    fn apply_loaded(&mut self, event: PlaybackEvent, ticks: i64) {
        self.pending_restore = None;
        let Some(track) = event.track else {
            return;
        };
        if self.last_load_ticks == Some(ticks)
            && self.track.as_ref().map(|t| t.id.as_str()) == Some(track.id.as_str())
        {
            return;
        }
        let loaded = track.with_fallback(self.known_tracks.get(&track.id));
        let changed = self.track.as_ref().map(|t| t.id.as_str()) != Some(loaded.id.as_str());
        let ended = self.track.as_ref().map_or(false, |old| {
            old.duration_ms > 0.0 && self.position_at(ticks) >= old.duration_ms - 500.0
        });
        let position = if changed || self.waiting_for_load || ended {
            0.0
        } else {
            self.position_at(ticks)
        };
        self.track = Some(loaded);
        self.position_ms = position;
        self.anchor_ticks = ticks;
        self.playing = true;
        self.waiting_for_load = false;
        self.process_id = event.process_id;
        self.last_load_ticks = Some(ticks);
    }

    fn apply_restore(&mut self, event: PlaybackEvent, ticks: i64) {
        let Some(incoming) = event.track else {
            return;
        };
        let Some(known) = self.known_tracks.get(&incoming.id).cloned() else {
            self.pending_restore = Some(PendingRestore {
                id: incoming.id,
                position_ms: event.position_ms,
                status: event.status,
                ticks,
                process_id: event.process_id,
            });
            return;
        };
        self.pending_restore = None;
        self.track = Some(known);
        self.position_ms = self.clamp_position(event.position_ms);
        self.anchor_ticks = ticks;
        self.playing = event.status == 1;
        self.waiting_for_load = false;
        self.process_id = event.process_id;
    }

    fn try_apply_pending_restore(&mut self) {
        let Some(pending) = self.pending_restore.clone() else {
            return;
        };
        let Some(known) = self.known_tracks.get(&pending.id).cloned() else {
            return;
        };
        self.pending_restore = None;
        self.track = Some(known);
        self.position_ms = self.clamp_position(pending.position_ms);
        self.anchor_ticks = pending.ticks;
        self.playing = pending.status == 1;
        self.waiting_for_load = false;
        self.process_id = pending.process_id;
        self.last_event_ticks = self.last_event_ticks.max(pending.ticks);
    }

    fn clamp_position(&self, position: f64) -> f64 {
        let max = self.track.as_ref().map(|t| t.duration_ms).unwrap_or(0.0);
        if max > 0.0 {
            position.clamp(0.0, max)
        } else {
            position.max(0.0)
        }
    }

    fn position_at(&self, ticks: i64) -> f64 {
        let extra = if self.playing {
            (ticks - self.anchor_ticks).max(0) as f64
        } else {
            0.0
        };
        self.clamp_position(self.position_ms + extra)
    }

    fn remember(&mut self, track: Option<TrackInfo>) {
        let Some(track) = track else {
            return;
        };
        if self.known_tracks.len() > 64 {
            self.known_tracks.clear();
        }
        let merged = track.with_fallback(self.known_tracks.get(&track.id));
        self.known_tracks.insert(merged.id.clone(), merged.clone());
        if self.track.as_ref().map(|t| t.id.as_str()) == Some(merged.id.as_str()) {
            self.track = Some(merged);
        }
    }
}

fn parse_line(line: &str, now_ticks: i64) -> Option<PlaybackEvent> {
    let header = header_regex().captures(line)?;
    let process_id = header.get(1)?.as_str().parse::<u32>().ok()?;
    let raw_ticks = header.get(2)?.as_str().parse::<u64>().ok()?;
    let ticks = unwrap_ticks(raw_ticks, now_ticks)?;
    if ticks < 0 || ticks > now_ticks + 5000 {
        return None;
    }

    if line.contains("exitApp") {
        return Some(PlaybackEvent {
            kind: EventKind::Exit,
            ticks,
            process_id,
            track: None,
            position_ms: 0.0,
            status: 0,
            exited_pid: None,
        });
    }
    if let Some(caps) = exited_regex().captures(line) {
        let exited_pid = caps.get(1).and_then(|m| m.as_str().parse::<u32>().ok());
        return Some(PlaybackEvent {
            kind: EventKind::Exit,
            ticks,
            process_id,
            track: None,
            position_ms: 0.0,
            status: 0,
            exited_pid,
        });
    }
    if let Some(caps) = seek_regex().captures(line) {
        if let Some(seconds) = caps.get(1).and_then(|m| m.as_str().parse::<f64>().ok()) {
            if seconds.is_finite() {
                return Some(PlaybackEvent {
                    kind: EventKind::Seek,
                    ticks,
                    process_id,
                    track: None,
                    position_ms: seconds * 1000.0,
                    status: 0,
                    exited_pid: None,
                });
            }
        }
    }
    if let Some(caps) = status_regex().captures(line) {
        if let Some(status) = caps.get(1).and_then(|m| m.as_str().parse::<i32>().ok()) {
            return Some(PlaybackEvent {
                kind: EventKind::Status,
                ticks,
                process_id,
                track: None,
                position_ms: 0.0,
                status,
                exited_pid: None,
            });
        }
    }
    if line.contains("appRestore") && line.contains("播放信息恢复") {
        return parse_restore(line, ticks, process_id);
    }

    let current_track = line.contains("\"refreshCurPlaying\"") && line.contains("curPlaying=");
    let metadata = line.contains("\"checkPlayPrivilege\"") || current_track;
    let play = line.contains("\"playOneTrackInPlayingList\"");
    let loaded = line.contains("\"native") && line.contains("load完成") && line.contains("\"songId\"");
    if !metadata && !play && !loaded {
        return None;
    }
    let data = extract_json(line)?;
    let inner = data.get("track").unwrap_or(&data);
    let id = read_string(inner, if loaded { "songId" } else { "id" });
    let numeric_id = id.parse::<u64>().ok().filter(|&v| v > 0)?;
    let title = read_string(inner, "name");
    let artist = inner
        .get("artists")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .map(|item| read_string(item, "name"))
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default();
    let duration_ms = read_number(inner, if loaded { "songDuration" } else { "duration" }).unwrap_or(0.0);
    let kind = if loaded {
        EventKind::Loaded
    } else if play {
        EventKind::PlayTrack
    } else {
        EventKind::Metadata
    };
    Some(PlaybackEvent {
        kind,
        ticks,
        process_id,
        track: Some(TrackInfo {
            id: numeric_id.to_string(),
            title,
            artist,
            duration_ms: duration_ms.max(0.0),
        }),
        position_ms: 0.0,
        status: 0,
        exited_pid: None,
    })
}

fn parse_restore(line: &str, ticks: i64, process_id: u32) -> Option<PlaybackEvent> {
    let data = extract_json(line)?;
    let id = read_string(&data, "id");
    let numeric_id = id.parse::<u64>().ok().filter(|&v| v > 0)?;
    let current = read_number(&data, "current").unwrap_or(0.0);
    let paused = data.get("pause").and_then(|v| v.as_bool()).unwrap_or(true);
    Some(PlaybackEvent {
        kind: EventKind::Restore,
        ticks,
        process_id,
        track: Some(TrackInfo {
            id: numeric_id.to_string(),
            title: String::new(),
            artist: String::new(),
            duration_ms: 0.0,
        }),
        position_ms: current.max(0.0),
        status: if paused { 2 } else { 1 },
        exited_pid: None,
    })
}

fn unwrap_ticks(raw: u64, now_ticks: i64) -> Option<i64> {
    if raw <= u32::MAX as u64 {
        let delta = (now_ticks as u32).wrapping_sub(raw as u32);
        Some(now_ticks - delta as i64)
    } else {
        i64::try_from(raw).ok()
    }
}

fn extract_json(line: &str) -> Option<Value> {
    let start = line.find('{')?;
    let end = line.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&line[start..=end]).ok()
}

fn read_string(value: &Value, key: &str) -> String {
    let Some(item) = value.get(key) else {
        return String::new();
    };
    match item {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn read_number(value: &Value, key: &str) -> Option<f64> {
    let item = value.get(key)?;
    match item {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.parse::<f64>().ok(),
        _ => None,
    }
}

fn header_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[(\d+):\d+:\d{4}/\d{6}:(\d+):").unwrap())
}

fn seek_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""setPlayingPosition"\s*,\s*(-?\d+(?:\.\d+)?)"#).unwrap())
}

fn status_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""native[^"]*state"\s*,\s*(\d+)"#).unwrap())
}

fn exited_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"Process\s+(\d+)\s+exited").unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_cloudmusic_log_bytes() {
        let table = decode_table();
        let encoded_newline = table.iter().position(|&b| b == b'\n').unwrap() as u8;
        assert_eq!(encoded_newline, ENCODED_NEWLINE);
        let sample = b"hello\nworld";
        let encoded: Vec<u8> = sample
            .iter()
            .map(|&plain| table.iter().position(|&b| b == plain).unwrap() as u8)
            .collect();
        assert_eq!(decode(&encoded), "hello\nworld");
    }

    #[test]
    fn parses_play_event_from_log_line() {
        let line = r#"[10272:7660:1224/123742:5897062:INFO:app.cpp(1225)] [2026-12-23 12:37:42] 【playing】,"playOneTrackInPlayingList",{"id":"2055880950","track":{"id":"2055880950","duration":276100,"name":"Autumn Howl","artists":[{"id":"53264427","name":"She is Legend"}]}}"#;
        let event = parse_line(line, 60_000_000).unwrap();
        assert_eq!(event.kind, EventKind::PlayTrack);
        let track = event.track.unwrap();
        assert_eq!(track.id, "2055880950");
        assert_eq!(track.title, "Autumn Howl");
        assert_eq!(track.artist, "She is Legend");
        assert_eq!(track.duration_ms, 276100.0);
    }

    #[test]
    fn parses_status_and_seek() {
        let status_line = r#"[1:2:1224/123742:5897203:INFO:app.cpp(1225)] [2026-12-23 12:37:42] 【playing】,"native播放state",2,"2055880950_VR2ZAD""#;
        let event = parse_line(status_line, 60_000_000).unwrap();
        assert_eq!(event.kind, EventKind::Status);
        assert_eq!(event.status, 2);

        let seek_line = r#"[1:2:1224/123742:100000:INFO:app.cpp(1225)] [2026-12-23 12:37:42] 【playing】,"setPlayingPosition",56"#;
        let event = parse_line(seek_line, 60_000_000).unwrap();
        assert_eq!(event.kind, EventKind::Seek);
        assert_eq!(event.position_ms, 56_000.0);
    }

    #[test]
    fn state_tracks_play_progress_and_pause() {
        let mut state = PlaybackState::default();
        let track = TrackInfo {
            id: "1".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            duration_ms: 200_000.0,
        };
        state.apply(PlaybackEvent {
            kind: EventKind::PlayTrack,
            ticks: 1000,
            process_id: 10,
            track: Some(track.clone()),
            position_ms: 0.0,
            status: 0,
            exited_pid: None,
        });
        state.apply(PlaybackEvent {
            kind: EventKind::Loaded,
            ticks: 1200,
            process_id: 10,
            track: Some(TrackInfo {
                id: "1".into(),
                title: String::new(),
                artist: String::new(),
                duration_ms: 0.0,
            }),
            position_ms: 0.0,
            status: 0,
            exited_pid: None,
        });
        assert_eq!(state.snapshot(2200).unwrap().position_ms, 1000.0);
        state.apply(PlaybackEvent {
            kind: EventKind::Status,
            ticks: 2200,
            process_id: 10,
            track: None,
            position_ms: 0.0,
            status: 2,
            exited_pid: None,
        });
        let snap = state.snapshot(9000).unwrap();
        assert!(!snap.playing);
        assert_eq!(snap.position_ms, 1000.0);
    }
}