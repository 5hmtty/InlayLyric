//! 网易云歌词源（搜索匹配 + 歌词 / 翻译 / 罗马音）。

use anyhow::{Context, Result};
use regex::Regex;
use reqwest::Client;
use serde_json::Value;
use std::sync::OnceLock;

use super::lrc;

pub const SEARCH_URL: &str = "https://music.163.com/api/search/get";
pub const LYRIC_URL: &str = "https://music.163.com/api/song/lyric";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const REFERER: &str = "https://music.163.com/";
const COVER_HINTS: [&str; 13] = [
    "原唱", "翻唱", "cover", "伴奏", "dj ", "remix", "片段", "铃声", "女声版", "男声版", "live", "instrumental", "inst.",
];

/// 歌词包：正文 + 翻译 + 罗马音。
#[derive(Debug, Clone, Default)]
pub struct Bundle {
    pub lrc: String,
    pub tlyric: String,
    pub romalrc: String,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Song {
    pub id: i64,
    pub name: String,
    pub artists: String,
    pub duration: i64,
}

fn bracket_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[（(\[【].*?[)）\]】]").unwrap())
}

fn noise_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\s+|["'·・,，.。!！?？\-—–/／&＆、;；]"#).unwrap())
}

/// 规范化歌名 / 歌手文本，用于相似度比较。
pub fn normalize(text: &str) -> String {
    let t = bracket_re().replace_all(text, "").replace('（', "(").replace('）', ")");
    noise_re().replace_all(&t, "").to_lowercase()
}

fn common_len(a: &[char], b: &[char]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let mut best = 0usize;
    let mut best_i = 0usize;
    let mut best_j = 0usize;
    let mut prev = vec![0usize; b.len() + 1];
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur.fill(0);
        for j in 1..=b.len() {
            if a[i - 1] == b[j - 1] {
                cur[j] = prev[j - 1] + 1;
                if cur[j] > best {
                    best = cur[j];
                    best_i = i;
                    best_j = j;
                }
            }
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    if best == 0 {
        return 0;
    }
    let ai = best_i - best;
    let bj = best_j - best;
    best + common_len(&a[..ai], &b[..bj]) + common_len(&a[best_i..], &b[best_j..])
}

/// 近似 difflib.SequenceMatcher.ratio。
pub fn similarity(a: &str, b: &str) -> f64 {
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    if ca.is_empty() && cb.is_empty() {
        return 1.0;
    }
    let total = ca.len() + cb.len();
    2.0 * common_len(&ca, &cb) as f64 / total as f64
}

/// 候选歌曲的匹配分。
pub fn candidate_score(cand: &Song, title: &str, artist: &str, duration_ms: Option<i64>) -> f64 {
    let title_sim = similarity(&normalize(&cand.name), &normalize(title));
    let norm_artist = normalize(artist);
    let artist_hit = if !norm_artist.is_empty() && normalize(&cand.artists).contains(&norm_artist) {
        1.0
    } else {
        0.0
    };
    let dur_hit = match duration_ms {
        Some(d) if cand.duration > 0 => {
            let diff = (cand.duration - d).abs() as f64 / 1000.0;
            if diff <= 2.0 {
                1.0
            } else if diff <= 5.0 {
                0.5
            } else {
                0.0
            }
        }
        _ => 0.0,
    };
    let penalty = if COVER_HINTS.iter().any(|h| cand.name.to_lowercase().contains(h)) {
        0.4
    } else {
        0.0
    };
    let base = if norm_artist.is_empty() {
        0.75 * title_sim + 0.25 * dur_hit
    } else {
        0.45 * title_sim + 0.35 * artist_hit + 0.20 * dur_hit
    };
    base - penalty
}

/// 搜索歌曲。
pub async fn search(client: &Client, title: &str, artist: &str, limit: u32) -> Result<Vec<Song>> {
    let query = format!("{title} {artist}").trim().to_string();
    let limit_s = limit.to_string();
    let resp = client
        .get(SEARCH_URL)
        .query(&[("s", query.as_str()), ("type", "1"), ("limit", limit_s.as_str())])
        .header("User-Agent", UA)
        .header("Referer", REFERER)
        .send()
        .await?
        .error_for_status()?;
    let data: Value = resp.json().await?;
    let songs = data
        .pointer("/result/songs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(songs.iter().map(parse_song).collect())
}

fn parse_song(v: &Value) -> Song {
    let artists = v
        .get("artists")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| a.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    Song {
        id: v.get("id").and_then(Value::as_i64).unwrap_or(0),
        name: v.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
        artists,
        duration: v.get("duration").and_then(Value::as_i64).unwrap_or(0),
    }
}

/// 搜歌并按分数挑最佳匹配。
pub async fn best_match(
    client: &Client,
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
    threshold: f64,
) -> Option<Song> {
    let cands = search(client, title, artist, 10).await.ok()?;
    if cands.is_empty() {
        return None;
    }
    let best = cands
        .into_iter()
        .max_by(|a, b| {
            let sa = candidate_score(a, title, artist, duration_ms);
            let sb = candidate_score(b, title, artist, duration_ms);
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        })?;
    if candidate_score(&best, title, artist, duration_ms) >= threshold {
        Some(best)
    } else {
        None
    }
}

/// 取一首歌的歌词全套（正文 / 翻译 / 罗马音）。
pub async fn lyric_bundle(client: &Client, song_id: &str) -> Result<Option<Bundle>> {
    let resp = client
        .get(LYRIC_URL)
        .query(&[("id", song_id), ("lv", "-1"), ("kv", "-1"), ("tv", "-1"), ("rv", "-1")])
        .header("User-Agent", UA)
        .header("Referer", REFERER)
        .send()
        .await?
        .error_for_status()?;
    let data: Value = resp.json().await?;
    let text = data
        .pointer("/lrc/lyric")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if lrc::parse(&text, "", "").is_empty() {
        return Ok(None);
    }
    Ok(Some(Bundle {
        lrc: text,
        tlyric: data.pointer("/tlyric/lyric").and_then(Value::as_str).unwrap_or("").to_string(),
        romalrc: data.pointer("/romalrc/lyric").and_then(Value::as_str).unwrap_or("").to_string(),
        cover_url: None,
    }))
}

fn https_url(url: &str) -> String {
    url.replacen("http://", "https://", 1)
}

/// 按歌曲 id 取专辑封面地址。
pub async fn track_cover(client: &Client, song_id: &str) -> Option<String> {
    if song_id.is_empty() {
        return None;
    }
    let ids = format!("[{song_id}]");
    let data: Value = client
        .get("https://music.163.com/api/song/detail")
        .query(&[("ids", ids.as_str())])
        .header("User-Agent", UA)
        .header("Referer", REFERER)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let pic = data.pointer("/songs/0/album/picUrl").and_then(Value::as_str)?;
    if pic.is_empty() {
        None
    } else {
        Some(https_url(pic))
    }
}

/// 按歌名/歌手搜索匹配歌曲并取专辑封面。
pub async fn search_cover(
    client: &Client,
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
) -> Option<String> {
    let cand = best_match(client, title, artist, duration_ms, 0.5).await?;
    track_cover(client, &cand.id.to_string()).await
}

/// 按歌名搜索并取歌词，返回 (歌词包, 置信度)。
pub async fn fetch(
    client: &Client,
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
) -> Result<Option<(Bundle, f64)>> {
    let Some(cand) = best_match(client, title, artist, duration_ms, 0.5).await else {
        return Ok(None);
    };
    let Some(mut bundle) = lyric_bundle(client, &cand.id.to_string()).await.context("lyric request")? else {
        return Ok(None);
    };
    bundle.cover_url = track_cover(client, &cand.id.to_string()).await;
    let score = candidate_score(&cand, title, artist, duration_ms);
    Ok(Some((bundle, score)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_similarity() {
        assert_eq!(normalize("起风了 (伴奏)"), "起风了");
        assert!(similarity("起风了", "起风了") > 0.99);
        assert!(similarity("起风了", "晴天") < 0.3);
    }
}