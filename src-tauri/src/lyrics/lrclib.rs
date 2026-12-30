//! LRCLIB 歌词源（免鉴权，作为网易云兜底）。

use anyhow::Result;
use reqwest::Client;
use serde_json::Value;

use super::netease::Bundle;

const API_GET: &str = "https://lrclib.net/api/get";
const API_SEARCH: &str = "https://lrclib.net/api/search";
const UA: &str = concat!("InlayLyric/", env!("CARGO_PKG_VERSION"));

fn bundle_from(v: &Value) -> Option<Bundle> {
    let synced = v.get("syncedLyrics").and_then(Value::as_str).unwrap_or("");
    if synced.is_empty() {
        return None;
    }
    Some(Bundle { lrc: synced.to_string(), tlyric: String::new(), romalrc: String::new(), cover_url: None })
}

/// 精确查歌词，返回 (歌词包, 置信度)。
pub async fn fetch(
    client: &Client,
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
) -> Result<Option<(Bundle, f64)>> {
    if let Some(dur) = duration_ms.filter(|d| *d > 0) {
        let seconds = format!("{}", dur / 1000);
        let resp = client
            .get(API_GET)
            .query(&[("track_name", title), ("artist_name", artist), ("duration", seconds.as_str())])
            .header("User-Agent", UA)
            .send()
            .await?;
        if resp.status().is_success() {
            if let Ok(v) = resp.json::<Value>().await {
                if let Some(bundle) = bundle_from(&v) {
                    return Ok(Some((bundle, 1.0)));
                }
            }
        }
    }

    let query = format!("{title} {artist}");
    let resp = client
        .get(API_SEARCH)
        .query(&[("q", query.as_str())])
        .header("User-Agent", UA)
        .send()
        .await?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let list: Vec<Value> = resp.json().await.unwrap_or_default();
    let title_low = title.to_lowercase();
    let artist_low = artist.to_lowercase();
    for item in &list {
        let Some(bundle) = bundle_from(item) else { continue };
        let name = item.get("trackName").and_then(Value::as_str).unwrap_or("").to_lowercase();
        let art = item.get("artistName").and_then(Value::as_str).unwrap_or("").to_lowercase();
        let name_hit = name.contains(&title_low) || title_low.contains(&name);
        let art_hit = art.contains(&artist_low) || artist_low.contains(&art);
        if name_hit && art_hit {
            return Ok(Some((bundle, 0.8)));
        }
    }
    Ok(None)
}