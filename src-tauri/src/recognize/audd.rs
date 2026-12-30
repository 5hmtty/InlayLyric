//! AudD 听歌识曲接口。

use anyhow::{bail, Context, Result};
use reqwest::multipart::{Form, Part};
use reqwest::Client;
use serde_json::Value;

use crate::recognize::{pcm16_wav, Match};

fn first_non_empty(strings: &[Option<&str>]) -> Option<String> {
    strings
        .iter()
        .flatten()
        .map(|text| text.trim())
        .find(|text| !text.is_empty())
        .map(str::to_string)
}

fn id_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn parse_timecode_ms(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_f64().map(|seconds| (seconds * 1000.0).round() as i64),
        Value::String(text) => {
            let mut total = 0i64;
            for part in text.trim().split(':') {
                let number: i64 = part.trim().parse().ok()?;
                total = total * 60 + number;
            }
            Some(total * 1000)
        }
        _ => None,
    }
}

fn parse_response(value: &Value, used_ms: i64) -> Option<Match> {
    if value.get("status").and_then(Value::as_str) != Some("success") {
        return None;
    }
    let result = value.get("result")?;
    if result.is_null() {
        return None;
    }
    let title = result.get("title").and_then(Value::as_str)?.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let artist = result
        .get("artist")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let album = result
        .get("album")
        .and_then(Value::as_str)
        .map(str::to_string);
    let apple = result.get("apple_music");
    let spotify = result.get("spotify");
    let apple_id = apple.and_then(|item| item.get("id")).and_then(id_text);
    let spotify_id = spotify.and_then(|item| item.get("id")).and_then(id_text);
    let song_link = result
        .get("song_link")
        .and_then(Value::as_str)
        .map(str::to_string);
    let track_id = apple_id
        .or(spotify_id)
        .or(song_link)
        .unwrap_or_else(|| title.clone());
    let cover_url = first_non_empty(&[
        apple
            .and_then(|item| item.pointer("/artwork/url"))
            .and_then(Value::as_str),
        spotify
            .and_then(|item| item.pointer("/album/images/0/url"))
            .and_then(Value::as_str),
    ]);
    let duration_ms = apple
        .and_then(|item| item.get("duration_ms"))
        .and_then(Value::as_i64)
        .or_else(|| {
            spotify
                .and_then(|item| item.get("duration_ms"))
                .and_then(Value::as_i64)
        });
    let timecode_ms = value
        .get("timecode")
        .or_else(|| result.get("timecode"))
        .and_then(parse_timecode_ms);
    Some(Match {
        provider: "audd".into(),
        track_id,
        title,
        artist,
        album,
        cover_url,
        duration_ms,
        play_offset_ms: timecode_ms.map(|offset| offset + used_ms),
        score: None,
    })
}

pub async fn identify(client: &Client, samples_16k: &[f32], token: &str) -> Result<Option<Match>> {
    let token = token.trim();
    if token.is_empty() {
        bail!("AudD token 为空");
    }
    let wav = pcm16_wav(samples_16k, 16_000);
    let form = Form::new()
        .text("api_token", token.to_string())
        .text("return", "apple_music,spotify")
        .part(
            "file",
            Part::bytes(wav)
                .file_name("sample.wav")
                .mime_str("audio/wav")
                .context("构造 AudD 音频分片失败")?,
        );
    let response = client
        .post("https://api.audd.io/")
        .multipart(form)
        .send()
        .await
        .context("请求 AudD 失败")?;
    let status = response.status();
    let value: Value = response.json().await.context("解析 AudD 响应失败")?;
    if !status.is_success() {
        bail!("AudD HTTP {status}: {}", value.to_string().chars().take(160).collect::<String>());
    }
    if value.get("status").and_then(Value::as_str) == Some("error") {
        let message = value
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        bail!("AudD 返回错误：{message}");
    }
    let used_ms = (samples_16k.len() as f32 / 16.0).round() as i64;
    Ok(parse_response(&value, used_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_audd_payload() {
        let value = json!({
            "status": "success",
            "result": {
                "artist": "麻枝准",
                "title": "インドラ",
                "album": "Indra",
                "song_link": "https://lis.tn/abc",
                "timecode": 42,
                "apple_music": {
                    "id": 123,
                    "artwork": { "url": "https://example.com/a.jpg" },
                    "duration_ms": 240000
                }
            }
        });
        let matched = parse_response(&value, 6000).expect("match");
        assert_eq!(matched.title, "インドラ");
        assert_eq!(matched.track_id, "123");
        assert_eq!(matched.duration_ms, Some(240_000));
        assert_eq!(matched.play_offset_ms, Some(48_000));
        assert_eq!(matched.cover_url.as_deref(), Some("https://example.com/a.jpg"));
    }

    #[test]
    fn null_result_is_no_match() {
        let value = json!({ "status": "success", "result": null });
        assert!(parse_response(&value, 6000).is_none());
    }
}