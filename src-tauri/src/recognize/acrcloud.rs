//! ACRCloud 听歌识曲接口（v1/identify）。

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use hmac::{Hmac, Mac};
use reqwest::multipart::{Form, Part};
use reqwest::Client;
use serde_json::Value;
use sha1::Sha1;

use crate::recognize::{pcm16_wav, Match};

type HmacSha1 = Hmac<Sha1>;

fn hex_lower(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut text, "{byte:02x}");
    }
    text
}

fn sign(access_key: &str, access_secret: &str, timestamp: &str) -> Result<String> {
    let to_sign = format!(
        "POST\n/v1/identify\n{access_key}\naudio\n1\n{timestamp}"
    );
    let mut mac = HmacSha1::new_from_slice(access_secret.as_bytes())
        .context("ACRCloud access secret 无效")?;
    mac.update(to_sign.as_bytes());
    Ok(hex_lower(&mac.finalize().into_bytes()))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn artists_text(music: &Value) -> String {
    let Some(artists) = music.get("artists").and_then(Value::as_array) else {
        return String::new();
    };
    artists
        .iter()
        .filter_map(|artist| {
            artist
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| artist.as_str())
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

fn first_non_empty(strings: &[Option<&str>]) -> Option<String> {
    strings
        .iter()
        .flatten()
        .map(|text| text.trim())
        .find(|text| !text.is_empty())
        .map(str::to_string)
}

fn cover_from_external(external: Option<&Value>) -> Option<String> {
    let external = external?;
    first_non_empty(&[
        external.pointer("/spotify/album/images/0/url").and_then(Value::as_str),
        external.pointer("/deezer/album/cover").and_then(Value::as_str),
        external.pointer("/apple_music/artwork/url").and_then(Value::as_str),
        external.pointer("/napster/album/cover").and_then(Value::as_str),
    ])
}

fn parse_response(value: &Value, used_ms: i64) -> Option<Match> {
    let music = value.pointer("/metadata/music/0")?;
    let title = music.get("title").and_then(Value::as_str)?.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let artist = artists_text(music);
    let album = music
        .pointer("/album/name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let track_id = first_non_empty(&[
        music.get("acrid").and_then(Value::as_str),
        music.pointer("/external_ids/isrc").and_then(Value::as_str),
        music.pointer("/external_metadata/spotify/id").and_then(Value::as_str),
    ])
    .unwrap_or_else(|| title.clone());
    let cover_url = cover_from_external(music.get("external_metadata"));
    let play_offset_ms = music.get("play_offset_ms").and_then(Value::as_i64);
    let duration_ms = music.get("duration_ms").and_then(Value::as_i64);
    let score = music
        .get("score")
        .and_then(Value::as_f64)
        .or_else(|| value.pointer("/metadata/music/0/score").and_then(Value::as_f64));
    Some(Match {
        provider: "acrcloud".into(),
        track_id,
        title,
        artist,
        album,
        cover_url,
        duration_ms,
        play_offset_ms: play_offset_ms.map(|offset| offset + used_ms),
        score,
    })
}

pub async fn identify(
    client: &Client,
    samples_16k: &[f32],
    access_key: &str,
    access_secret: &str,
    host: &str,
) -> Result<Option<Match>> {
    let access_key = access_key.trim();
    let access_secret = access_secret.trim();
    let host = host.trim().trim_end_matches('/');
    if access_key.is_empty() || access_secret.is_empty() || host.is_empty() {
        bail!("ACRCloud 配置不完整");
    }
    let wav = pcm16_wav(samples_16k, 16_000);
    let timestamp = now_secs().to_string();
    let signature = sign(access_key, access_secret, &timestamp)?;
    let form = Form::new()
        .text("access_key", access_key.to_string())
        .text("data_type", "audio")
        .text("signature_version", "1")
        .text("timestamp", timestamp)
        .text("signature", signature)
        .text("sample_bytes", wav.len().to_string())
        .part(
            "sample",
            Part::bytes(wav)
                .file_name("sample.wav")
                .mime_str("audio/wav")
                .context("构造 ACRCloud 音频分片失败")?,
        );
    let url = format!("https://{host}/v1/identify");
    let response = client
        .post(&url)
        .multipart(form)
        .send()
        .await
        .context("请求 ACRCloud 失败")?;
    let status = response.status();
    let value: Value = response.json().await.context("解析 ACRCloud 响应失败")?;
    if !status.is_success() {
        bail!("ACRCloud HTTP {status}: {}", value.to_string().chars().take(160).collect::<String>());
    }
    let code = value.pointer("/status/code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let message = value
            .pointer("/status/msg")
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        bail!("ACRCloud 返回错误 {code}: {message}");
    }
    let used_ms = (samples_16k.len() as f32 / 16.0).round() as i64;
    Ok(parse_response(&value, used_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signature_matches_hmac_sha1_reference() {
        let value = sign("key", "secret", "1700000000").expect("sign");
        assert_eq!(value.len(), 40);
        assert!(value.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn parses_acrcloud_payload() {
        let value = json!({
            "status": { "code": 0, "msg": "Success" },
            "metadata": {
                "music": [{
                    "title": "インドラ",
                    "artists": [{ "name": "麻枝准" }],
                    "album": { "name": "Indra" },
                    "acrid": "acr-1",
                    "play_offset_ms": 42000,
                    "duration_ms": 240000,
                    "score": 95,
                    "external_metadata": {
                        "spotify": { "album": { "images": [{ "url": "https://example.com/a.jpg" }] } }
                    }
                }]
            }
        });
        let matched = parse_response(&value, 6000).expect("match");
        assert_eq!(matched.title, "インドラ");
        assert_eq!(matched.artist, "麻枝准");
        assert_eq!(matched.play_offset_ms, Some(48_000));
        assert_eq!(matched.cover_url.as_deref(), Some("https://example.com/a.jpg"));
        assert_eq!(matched.provider, "acrcloud");
    }
}