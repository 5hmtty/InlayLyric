//! QQ 音乐听歌识曲（非官方接口）。
//!
//! 接口路径、8 kHz PCM 传输格式与字段编码参考 Librezam：
//! https://github.com/FoxRefire/Librezam （AGPL-3.0）
//! 原文件：backendModules/tencentGuess.js

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use base64::Engine;
use reqwest::Client;
use serde_json::Value;

use crate::capture::resample;
use crate::recognize::Match;

const SAMPLE_RATE: u32 = 8_000;
const MAX_SECONDS: usize = 12;
const ENDPOINT: &str = "https://c6.y.qq.com/youtu/humming/search";

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

fn pcm16_base64(samples_8k: &[f32]) -> String {
    let mut bytes = Vec::with_capacity(samples_8k.len() * 2);
    for sample in samples_8k {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn decode_text(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| value.to_string())
}

fn parse_seconds_ms(value: Option<&Value>) -> Option<i64> {
    let seconds = match value? {
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        Value::Number(number) => number.as_f64()?,
        _ => return None,
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    Some((seconds * 1000.0).round() as i64)
}

fn text_field<'a>(item: &'a Value, key: &str) -> &'a str {
    item.get(key).and_then(Value::as_str).unwrap_or("")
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

fn parse_response(value: &Value, used_ms: i64) -> Option<Match> {
    if value.get("message").and_then(Value::as_str) == Some("not_match") {
        return None;
    }
    let first = value.pointer("/songlist/0")?;
    let title = decode_text(text_field(first, "songname"));
    if title.trim().is_empty() {
        return None;
    }
    let artist = decode_text(text_field(first, "singername"));
    let album = {
        let decoded = decode_text(text_field(first, "albumname"));
        (!decoded.trim().is_empty()).then_some(decoded)
    };
    let album_mid = text_field(first, "albummid");
    let song_mid = text_field(first, "songmid").trim();
    let track_id = if !song_mid.is_empty() {
        song_mid.to_string()
    } else {
        first
            .get("songid")
            .map(Value::to_string)
            .unwrap_or_else(|| title.clone())
    };
    let duration_ms = first
        .get("playtime")
        .and_then(Value::as_i64)
        .filter(|seconds| *seconds > 0)
        .map(|seconds| seconds * 1000);
    let offset_ms = parse_seconds_ms(first.get("offset"))
        .or_else(|| parse_seconds_ms(value.pointer("/results/0/offset")));
    let analyzed_ms = parse_seconds_ms(value.get("req_length")).unwrap_or(used_ms);
    let play_offset_ms = offset_ms.map(|offset| offset + analyzed_ms);
    let score = value
        .pointer("/results/0/lcs")
        .and_then(Value::as_f64)
        .map(|lcs| lcs / 100.0);
    Some(Match {
        provider: "qq".into(),
        track_id,
        title,
        artist,
        album,
        cover_url: cover_url(album_mid),
        duration_ms,
        play_offset_ms,
        score,
    })
}

async fn request(client: &Client, samples_8k: &[f32], fp_type: u8) -> Result<Value> {
    let body = pcm16_base64(samples_8k);
    let session_id = now_ms();
    let url = format!("{ENDPOINT}?sessionid={session_id}&recognizetype=1&fpType={fp_type}");
    let response = client
        .post(&url)
        .header("Content-Type", "text/plain;charset=UTF-8")
        .body(body)
        .send()
        .await
        .context("请求 QQ 音乐识曲失败")?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        bail!(
            "QQ 音乐识曲 HTTP {status}: {}",
            text.chars().take(160).collect::<String>()
        );
    }
    let value: Value = response.json().await.context("解析 QQ 音乐识曲响应失败")?;
    let ret = value.get("ret").and_then(Value::as_i64).unwrap_or(0);
    if ret != 0 {
        let message = value.get("message").and_then(Value::as_str).unwrap_or("");
        bail!("QQ 音乐识曲返回 ret={ret} message={message}");
    }
    Ok(value)
}

/// 识别 16 kHz 单声道 PCM。
pub async fn identify_16k(client: &Client, samples_16k: &[f32]) -> Result<Option<Match>> {
    if samples_16k.len() < 8_000 {
        bail!("QQ 音乐识曲需要至少 0.5 秒音频");
    }
    let samples_8k = resample::resample_linear(samples_16k, 16_000, SAMPLE_RATE);
    let slice = if samples_8k.len() > MAX_SECONDS * SAMPLE_RATE as usize {
        &samples_8k[samples_8k.len() - MAX_SECONDS * SAMPLE_RATE as usize..]
    } else {
        &samples_8k
    };
    let value = request(client, slice, 5).await?;
    let used_ms = (slice.len() as f32 / SAMPLE_RATE as f32 * 1000.0).round() as i64;
    Ok(parse_response(&value, used_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_base64_names_and_offset_with_analyzed_length() {
        let value = json!({
            "req_length": "5.908",
            "ret": 0,
            "status": 1,
            "results": [{ "id": 561613897, "lcs": 100, "offset": "272.704", "type": "music" }],
            "songlist": [{
                "songid": 561613897,
                "songmid": "003Jlhd23EIJwu",
                "songname": "R29vZG5pZ2h0IFNldmVuIFNlYXM=",
                "singername": "6bq75p6d5YeGICjjgb7jgYjjgaAg44GY44KF44KTKQ==",
                "albummid": "004Vgbzr4566AX",
                "albumname": "R29vZG5pZ2h0IFNldmVuIFNlYXM=",
                "playtime": 312,
                "offset": "272.704"
            }]
        });
        let matched = parse_response(&value, 5908).expect("match");
        assert_eq!(matched.provider, "qq");
        assert_eq!(matched.title, "Goodnight Seven Seas");
        assert_eq!(matched.artist, "麻枝准 (まえだ じゅん)");
        assert_eq!(matched.track_id, "003Jlhd23EIJwu");
        assert_eq!(matched.duration_ms, Some(312_000));
        assert_eq!(matched.play_offset_ms, Some(278_612));
        assert_eq!(matched.score, Some(1.0));
        assert_eq!(
            matched.cover_url.as_deref(),
            Some("https://y.gtimg.cn/music/photo_new/T002R300x300M000004Vgbzr4566AX.jpg")
        );
    }

    #[test]
    fn not_match_returns_none() {
        let value = json!({ "ret": 0, "code": 0, "subcode": -1, "message": "not_match" });
        assert!(parse_response(&value, 5908).is_none());
    }

    #[test]
    fn request_pcm_is_little_endian_pcm16_base64() {
        let encoded = pcm16_base64(&[0.0, 0.5]);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("base64");
        assert_eq!(bytes.len(), 4);
        assert_eq!(&bytes[0..2], &0i16.to_le_bytes());
        assert_eq!(&bytes[2..4], &16383i16.to_le_bytes());
    }
}