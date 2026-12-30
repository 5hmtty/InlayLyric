//! 歌词获取服务：缓存优先，多源依次尝试。

use anyhow::Result;
use reqwest::Client;
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

use super::cache::LyricsCache;
use super::lrc::{self, Line};
use super::{lrclib, netease, qq};
use crate::recognize::Match;
use crate::settings::Settings;

/// 一次歌词获取的结果。
#[derive(Debug, Clone, Serialize)]
pub struct LyricResult {
    pub lines: Vec<Line>,
    pub source: String,
    pub score: f64,
    pub has_trans: bool,
    pub has_roman: bool,
    pub from_cache: bool,
    pub cover_url: Option<String>,
}

/// 歌词服务。
pub struct LyricsService {
    cache: Mutex<LyricsCache>,
}

impl LyricsService {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self { cache: Mutex::new(LyricsCache::open(path)?) })
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&crate::settings::db_path())
    }

    /// 查缓存；命中则返回结果。
    pub fn cached(&self, cache_key: &str) -> Option<LyricResult> {
        let cache = self.cache.lock().ok()?;
        let hit = cache.get_lyrics(cache_key).ok()??;
        let lines = lrc::parse(&hit.lrc_text, &hit.trans_lrc, &hit.roman_lrc);
        if lines.is_empty() {
            return None;
        }
        Some(build_result(lines, &hit.source, 1.0, true, hit.cover_url))
    }

    /// 按设置顺序获取歌词，并写入缓存。
    pub async fn fetch(&self, client: &Client, settings: &Settings, m: &Match) -> Option<LyricResult> {
        let key = m.key();
        let title = &m.title;
        let artist = &m.artist;
        if let Some(mut hit) = self.cached(&key) {
            if hit.cover_url.is_none() {
                let cover = match m.cover_url.clone() {
                    Some(c) => Some(c),
                    None if m.provider == "netease" && !m.track_id.is_empty() => {
                        netease::track_cover(client, &m.track_id).await
                    }
                    None => netease::search_cover(client, title, artist, m.duration_ms).await,
                };
                if let Some(url) = cover {
                    hit.cover_url = Some(url.clone());
                    if let Ok(cache) = self.cache.lock() {
                        let _ = cache.set_cover_url(&key, &url);
                    }
                }
            }
            return Some(hit);
        }

        for source in &settings.lyrics_sources {
            let fetched: Option<(netease::Bundle, f64, &str)> = match source.as_str() {
                "netease" => {
                    if m.provider == "netease" && !m.track_id.is_empty() {
                        match netease::lyric_bundle(client, &m.track_id).await {
                            Ok(Some(mut b)) => {
                                b.cover_url = match m.cover_url.clone() {
                                    Some(c) => Some(c),
                                    None => netease::track_cover(client, &m.track_id).await,
                                };
                                Some((b, 1.0, "netease"))
                            }
                            _ => match netease::fetch(client, title, artist, m.duration_ms).await {
                                Ok(Some((b, s))) => Some((b, s, "netease-search")),
                                _ => None,
                            },
                        }
                    } else {
                        match netease::fetch(client, title, artist, m.duration_ms).await {
                            Ok(Some((b, s))) => Some((b, s, "netease-search")),
                            _ => None,
                        }
                    }
                }
                "lrclib" => match lrclib::fetch(client, title, artist, m.duration_ms).await {
                    Ok(Some((b, s))) => Some((b, s, "lrclib")),
                    _ => None,
                },
                "qq" => match qq::fetch(client, title, artist, m.duration_ms).await {
                    Ok(Some((b, s))) => Some((b, s, "qq")),
                    _ => None,
                },
                _ => None,
            };
            let Some((bundle, score, used_source)) = fetched else { continue };
            let lines = lrc::parse(&bundle.lrc, &bundle.tlyric, &bundle.romalrc);
            if lines.is_empty() {
                continue;
            }
            let cover_url = bundle.cover_url.clone().or_else(|| m.cover_url.clone());
            if let Ok(cache) = self.cache.lock() {
                let _ = cache.put(
                    &key,
                    &m.provider,
                    title,
                    artist,
                    m.album.as_deref(),
                    m.duration_ms,
                    cover_url.as_deref(),
                    used_source,
                    &bundle.lrc,
                    Some(score),
                    &bundle.tlyric,
                    &bundle.romalrc,
                );
            }
            return Some(build_result(lines, used_source, score, false, cover_url));
        }
        None
    }

    pub fn stats(&self) -> (i64, i64) {
        self.cache.lock().ok().and_then(|c| c.stats().ok()).unwrap_or((0, 0))
    }
}

fn build_result(
    lines: Vec<Line>,
    source: &str,
    score: f64,
    from_cache: bool,
    cover_url: Option<String>,
) -> LyricResult {
    let has_trans = lines.iter().any(|l| !l.trans.is_empty());
    let has_roman = lines.iter().any(|l| !l.roman.is_empty());
    LyricResult {
        lines,
        source: source.to_string(),
        score,
        has_trans,
        has_roman,
        from_cache,
        cover_url,
    }
}