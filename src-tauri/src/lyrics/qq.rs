//! QQ 音乐歌词源（搜索匹配 + 歌词 / 翻译）。

use anyhow::Result;
use reqwest::Client;
use serde_json::Value;

use super::lrc;
use super::netease::{self, Bundle, Song};

const SEARCH_URL: &str = "https://c.y.qq.com/soso/fcgi-bin/client_search_cp";
const LYRIC_URL: &str = "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const REFERER: &str = "https://y.qq.com/";

#[derive(Debug, Clone)]
struct Candidate {
    song: Song,
    mid: String,
    album_mid: String,
}

fn parse_song(value: &Value) -> Option<Candidate> {
    let mid = value.get("mid").and_then(Value::as_str).unwrap_or("").to_string();
    if mid.is_empty() {
        return None;
    }
    let artists = value
        .get("singer")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let seconds = value.get("interval").and_then(Value::as_i64).unwrap_or(0);
    let album_mid = value
        .pointer("/album/mid")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(Candidate {
        song: Song {
            id: 0,
            name: value.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
            artists,
            duration: seconds * 1000,
        },
        mid,
        album_mid,
    })
}

async fn search(client: &Client, title: &str, artist: &str, limit: u32) -> Result<Vec<Candidate>> {
    let query = format!("{title} {artist}").trim().to_string();
    let limit_text = limit.to_string();
    let resp = client
        .get(SEARCH_URL)
        .query(&[
            ("w", query.as_str()),
            ("format", "json"),
            ("p", "1"),
            ("n", limit_text.as_str()),
            ("cr", "1"),
            ("new_json", "1"),
        ])
        .header("User-Agent", UA)
        .header("Referer", REFERER)
        .send()
        .await?
        .error_for_status()?;
    let data: Value = resp.json().await?;
    let list = data
        .pointer("/data/song/list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(list.iter().filter_map(parse_song).collect())
}

async fn best_match(
    client: &Client,
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
    threshold: f64,
) -> Option<Candidate> {
    let candidates = search(client, title, artist, 10).await.ok()?;
    let best = candidates.into_iter().max_by(|a, b| {
        let sa = netease::candidate_score(&a.song, title, artist, duration_ms);
        let sb = netease::candidate_score(&b.song, title, artist, duration_ms);
        sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
    })?;
    if netease::candidate_score(&best.song, title, artist, duration_ms) >= threshold {
        Some(best)
    } else {
        None
    }
}

fn cover_url(album_mid: &str) -> Option<String> {
    if album_mid.is_empty() {
        None
    } else {
        Some(format!(
            "https://y.gtimg.cn/music/photo_new/T002R300x300M000{album_mid}.jpg"
        ))
    }
}

async fn lyric_bundle(client: &Client, song_mid: &str) -> Result<Option<Bundle>> {
    let resp = client
        .get(LYRIC_URL)
        .query(&[
            ("songmid", song_mid),
            ("format", "json"),
            ("nobase64", "1"),
            ("g_tk", "5381"),
            ("trans", "1"),
        ])
        .header("User-Agent", UA)
        .header("Referer", REFERER)
        .send()
        .await?
        .error_for_status()?;
    let data: Value = resp.json().await?;
    if data.get("retcode").and_then(Value::as_i64).unwrap_or(0) != 0 {
        return Ok(None);
    }
    let text = data.get("lyric").and_then(Value::as_str).unwrap_or("");
    if lrc::parse(text, "", "").is_empty() {
        return Ok(None);
    }
    let trans = data.get("trans").and_then(Value::as_str).unwrap_or("");
    Ok(Some(Bundle {
        lrc: text.to_string(),
        tlyric: trans.to_string(),
        romalrc: String::new(),
        cover_url: None,
    }))
}

/// 按歌名/歌手搜索并取歌词，返回 (歌词包, 置信度)。
pub async fn fetch(
    client: &Client,
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
) -> Result<Option<(Bundle, f64)>> {
    let Some(candidate) = best_match(client, title, artist, duration_ms, 0.5).await else {
        return Ok(None);
    };
    let Some(mut bundle) = lyric_bundle(client, &candidate.mid).await? else {
        return Ok(None);
    };
    bundle.cover_url = cover_url(&candidate.album_mid);
    let score = netease::candidate_score(&candidate.song, title, artist, duration_ms);
    Ok(Some((bundle, score)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_search_candidate() {
        let value = json!({
            "mid": "0040SXaa1OIGJs",
            "name": "インドラ",
            "interval": 269,
            "singer": [{ "name": "麻枝准" }, { "name": "やなぎなぎ" }],
            "album": { "mid": "001CPmlI40Et1G" }
        });
        let candidate = parse_song(&value).expect("candidate");
        assert_eq!(candidate.mid, "0040SXaa1OIGJs");
        assert_eq!(candidate.song.name, "インドラ");
        assert_eq!(candidate.song.artists, "麻枝准 やなぎなぎ");
        assert_eq!(candidate.song.duration, 269_000);
        assert_eq!(candidate.album_mid, "001CPmlI40Et1G");
        assert_eq!(
            cover_url(&candidate.album_mid).as_deref(),
            Some("https://y.gtimg.cn/music/photo_new/T002R300x300M000001CPmlI40Et1G.jpg")
        );
    }
}