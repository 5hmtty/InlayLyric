//! 网易云听歌识曲接口：本地算 afp 指纹，POST audio/match。

use anyhow::{bail, Context, Result};
use reqwest::Client;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

use super::netease_fp::{fingerprint_pcm, FpInfo};
use super::Match;

pub const MATCH_URL: &str = "https://interface.music.163.com/api/music/audio/match";

/// 组装表单字段，返回 (表单, 实际使用毫秒数, 表单 duration)。
pub fn build_form(
    pcm: &[f32],
    sample_rate: u32,
    seconds: f32,
) -> Result<(Vec<(String, String)>, i64, FpInfo)> {
    let (raw, duration, info) = fingerprint_pcm(pcm, sample_rate, seconds)?;
    let used_ms = (info.used * 1000.0).round() as i64;
    let form = vec![
        ("sessionId".to_string(), new_session_id()),
        ("algorithmCode".to_string(), "shazam_v2".to_string()),
        ("duration".to_string(), duration.to_string()),
        ("rawdata".to_string(), raw),
        ("times".to_string(), "2".to_string()),
        ("decrypt".to_string(), "1".to_string()),
    ];
    Ok((form, used_ms, info))
}

/// 生成会话 id（uuid v4 形状）。
fn new_session_id() -> String {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let mix = n ^ (pid << 64);
    format!(
        "{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}",
        (mix & 0xffff_ffff) as u32,
        ((mix >> 32) & 0xffff) as u16,
        ((mix >> 48) & 0xfff) as u16,
        ((mix >> 60) & 0xfff) as u16,
        (mix & 0xffff_ffff_ffff) as u64
    )
}

/// 调用网易云识曲，成功返回带偏移的 Match；没认出来返回 None。
pub async fn identify(
    client: &Client,
    pcm: &[f32],
    sample_rate: u32,
    seconds: f32,
) -> Result<Option<Match>> {
    if pcm.len() < sample_rate as usize {
        return Ok(None);
    }
    let (form, used_ms, _info) = build_form(pcm, sample_rate, seconds)?;
    let resp = client
        .post(MATCH_URL)
        .header("accept", "*/*")
        .header("accept-language", "zh-CN,zh;q=0.9,zh;q=0.8")
        .header("cache-control", "no-cache")
        .header("pragma", "no-cache")
        .header("sec-ch-ua-platform", "\"Windows\"")
        .header("sec-fetch-dest", "empty")
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-site", "none")
        .form(&form)
        .send()
        .await
        .context("request failed")?
        .error_for_status()?;
    let payload: Value = resp.json().await.context("invalid json")?;

    if let Some(code) = payload.get("code").and_then(Value::as_i64) {
        if code != 200 {
            let msg = payload.get("message").and_then(Value::as_str).unwrap_or("");
            bail!("网易云识曲返回 code={code} msg={msg}");
        }
    }
    let results = payload
        .pointer("/data/result")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut top: Option<&Value> = None;
    for item in &results {
        let start_ms = item.get("startTime").and_then(Value::as_i64).unwrap_or(0);
        let dur = item
            .pointer("/song/duration")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let valid = start_ms >= 0 && (dur == 0 || start_ms + used_ms <= dur + 1500);
        if valid {
            top = Some(item);
            break;
        }
    }
    let Some(top) = top else {
        return Ok(None);
    };

    let song = top.get("song").cloned().unwrap_or(Value::Null);
    let artists = song
        .get("artists")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| a.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    let title = song
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let track_id = song
        .get("id")
        .and_then(Value::as_i64)
        .map(|v| v.to_string())
        .unwrap_or_default();
    let album = song
        .pointer("/album/name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let pic = song
        .pointer("/album/picUrl")
        .and_then(Value::as_str)
        .unwrap_or("");
    let cover_url = if pic.is_empty() {
        None
    } else if let Some(rest) = pic.strip_prefix("http://") {
        Some(format!("https://{rest}"))
    } else {
        Some(pic.to_string())
    };
    let start_ms = top.get("startTime").and_then(Value::as_i64).unwrap_or(0);
    let duration_ms = song
        .get("duration")
        .and_then(Value::as_i64)
        .filter(|&d| d > 0);

    Ok(Some(Match {
        provider: "netease".into(),
        track_id,
        title,
        artist: artists,
        album,
        cover_url,
        duration_ms,
        play_offset_ms: Some(start_ms + used_ms),
        score: None,
    }))
}

/// 当前 Unix 时间戳（秒）。
pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}