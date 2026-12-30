//! Shazam 听歌识曲。
//!
//! 指纹算法、签名编码与请求协议移植自 SongRec：
//! https://github.com/marin-m/SongRec （GPL-3.0-or-later）
//! 原文件：songrec/src/core/fingerprinting/{algorithm,signature_format,communication}.rs

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use base64::Engine;
use crc32fast::Hasher;
use reqwest::Client;
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use serde_json::{json, Value};

use crate::capture::resample;
use crate::recognize::Match;

const SAMPLE_RATE: u32 = 16_000;
const FFT_SIZE: usize = 2048;
const HANN_SIZE: usize = 128;
const BIN_COUNT: usize = 1025;
const MAX_SECONDS: usize = 12;
const DATA_URI_PREFIX: &str = "data:audio/vnd.shazam.sig;base64,";
const SHAZAM_URL: &str = "https://amp.shazam.com/discovery/v5/en/US/android/-/tag";
const SHAZAM_QUERY: &str =
    "?sync=true&webv3=true&sampling=true&connected=&shazamapiversion=v3&sharehub=true&video=v3";
const USER_AGENT: &str = "Dalvik/2.1.0 (Linux; U; Android 5.0.2; VS980 4G Build/LRX22G)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrequencyBand {
    _250_520 = 0,
    _520_1450 = 1,
    _1450_3500 = 2,
    _3500_5500 = 3,
}

#[derive(Debug, Clone, Copy)]
struct FrequencyPeak {
    fft_pass_number: u32,
    peak_magnitude: u16,
    corrected_peak_frequency_bin: u16,
}

struct DecodedSignature {
    sample_rate_hz: u32,
    number_samples: u32,
    frequency_band_to_sound_peaks: [Vec<FrequencyPeak>; 4],
}

fn hanning_window() -> &'static [f32; FFT_SIZE] {
    static WINDOW: OnceLock<[f32; FFT_SIZE]> = OnceLock::new();
    WINDOW.get_or_init(|| {
        let mut values = [0.0f32; FFT_SIZE];
        for (index, value) in values.iter_mut().enumerate() {
            *value = 0.5 - 0.5 * ((2.0 * std::f32::consts::PI * index as f32) / FFT_SIZE as f32).cos();
        }
        values
    })
}

impl DecodedSignature {
    fn encode_to_binary(&self) -> Result<Vec<u8>> {
        let shift = match self.sample_rate_hz {
            8_000 => 1,
            11_025 => 2,
            16_000 => 3,
            32_000 => 4,
            44_100 => 5,
            48_000 => 6,
            other => bail!("不支持的 Shazam 采样率：{other}"),
        };
        let mut data = Vec::new();
        let mut head = Vec::with_capacity(48);
        head.extend_from_slice(&0xcafe2580u32.to_le_bytes());
        head.extend_from_slice(&0u32.to_le_bytes());
        head.extend_from_slice(&0u32.to_le_bytes());
        head.extend_from_slice(&0x94119c00u32.to_le_bytes());
        head.extend_from_slice(&[0u8; 12]);
        head.extend_from_slice(&((shift as u32) << 27).to_le_bytes());
        head.extend_from_slice(&[0u8; 8]);
        head.extend_from_slice(
            &(self.number_samples + (self.sample_rate_hz as f32 * 0.24) as u32).to_le_bytes(),
        );
        head.extend_from_slice(&((15 << 19) + 0x40000u32).to_le_bytes());
        data.extend_from_slice(&head);
        data.extend_from_slice(&0x40000000u32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());

        for (band_index, peaks) in self.frequency_band_to_sound_peaks.iter().enumerate() {
            if peaks.is_empty() {
                continue;
            }
            let mut chunk = Vec::new();
            let mut last_pass = 0u32;
            for peak in peaks {
                if peak.fft_pass_number < last_pass {
                    continue;
                }
                let delta = peak.fft_pass_number - last_pass;
                if delta >= 255 {
                    chunk.push(0xff);
                    chunk.extend_from_slice(&peak.fft_pass_number.to_le_bytes());
                } else {
                    chunk.push(delta as u8);
                }
                chunk.extend_from_slice(&peak.peak_magnitude.to_le_bytes());
                chunk.extend_from_slice(&peak.corrected_peak_frequency_bin.to_le_bytes());
                last_pass = peak.fft_pass_number;
            }
            data.extend_from_slice(&(0x60030040u32 + band_index as u32).to_le_bytes());
            data.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            data.extend_from_slice(&chunk);
            while data.len() % 4 != 0 {
                data.push(0);
            }
        }

        let total = data.len() as u32;
        data[8..12].copy_from_slice(&(total - 48).to_le_bytes());
        data[52..56].copy_from_slice(&(total - 48).to_le_bytes());
        let mut hasher = Hasher::new();
        hasher.update(&data[8..]);
        data[4..8].copy_from_slice(&hasher.finalize().to_le_bytes());
        Ok(data)
    }

    fn encode_to_uri(&self) -> Result<String> {
        Ok(format!(
            "{DATA_URI_PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(self.encode_to_binary()?)
        ))
    }
}

struct SignatureGenerator {
    ring: Vec<i16>,
    ring_index: usize,
    reordered: Vec<Complex32>,
    fft_plan: Arc<dyn Fft<f32>>,
    fft_outputs: Vec<[f32; BIN_COUNT]>,
    fft_outputs_index: u8,
    spread_outputs: Vec<[f32; BIN_COUNT]>,
    spread_outputs_index: u8,
    spread_count: u32,
    signature: DecodedSignature,
}

impl SignatureGenerator {
    fn new(number_samples: u32) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        Self {
            ring: vec![0i16; FFT_SIZE],
            ring_index: 0,
            reordered: vec![Complex32::new(0.0, 0.0); FFT_SIZE],
            fft_plan: planner.plan_fft_forward(FFT_SIZE),
            fft_outputs: vec![[0.0f32; BIN_COUNT]; 256],
            fft_outputs_index: 0,
            spread_outputs: vec![[0.0f32; BIN_COUNT]; 256],
            spread_outputs_index: 0,
            spread_count: 0,
            signature: DecodedSignature {
                sample_rate_hz: SAMPLE_RATE,
                number_samples,
                frequency_band_to_sound_peaks: Default::default(),
            },
        }
    }

    fn make_signature(samples_16k: &[f32]) -> DecodedSignature {
        let mut generator = Self::new(samples_16k.len() as u32);
        let pcm: Vec<i16> = samples_16k
            .iter()
            .map(|sample| (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
            .collect();
        for chunk in pcm.chunks_exact(HANN_SIZE) {
            generator.do_fft(chunk);
            generator.do_peak_spreading();
            generator.spread_count += 1;
            if generator.spread_count >= 46 {
                generator.do_peak_recognition();
            }
        }
        generator.signature
    }

    fn do_fft(&mut self, chunk: &[i16]) {
        self.ring[self.ring_index..self.ring_index + HANN_SIZE].copy_from_slice(chunk);
        self.ring_index = (self.ring_index + HANN_SIZE) & (FFT_SIZE - 1);
        let window = hanning_window();
        for index in 0..FFT_SIZE {
            let sample = self.ring[(index + self.ring_index) & (FFT_SIZE - 1)] as f32;
            self.reordered[index] = Complex32::new(sample * window[index], 0.0);
        }
        self.fft_plan.process(&mut self.reordered);
        let output = &mut self.fft_outputs[self.fft_outputs_index as usize];
        for (result, complex) in output.iter_mut().zip(self.reordered.iter()) {
            *result =
                ((complex.re * complex.re + complex.im * complex.im) / (1u32 << 17) as f32)
                    .max(0.0000000001);
        }
        self.fft_outputs_index = self.fft_outputs_index.wrapping_add(1);
    }

    fn do_peak_spreading(&mut self) {
        let real = self.fft_outputs[self.fft_outputs_index.wrapping_sub(1) as usize];
        let current = &mut self.spread_outputs[self.spread_outputs_index as usize];
        *current = real;
        for position in 0..=1022 {
            current[position] = current[position]
                .max(current[position + 1])
                .max(current[position + 2]);
        }
        let spread_copy = *current;
        for position in 0..=1024 {
            for former in [1usize, 3, 6] {
                let former_output = &mut self.spread_outputs
                    [self.spread_outputs_index.wrapping_sub(former as u8) as usize];
                former_output[position] = former_output[position].max(spread_copy[position]);
            }
        }
        self.spread_outputs_index = self.spread_outputs_index.wrapping_add(1);
    }

    fn do_peak_recognition(&mut self) {
        let fft_minus_46 = self.fft_outputs[self.fft_outputs_index.wrapping_sub(46) as usize];
        let fft_minus_49 =
            self.spread_outputs[self.spread_outputs_index.wrapping_sub(49) as usize];
        for bin_position in 10..=1014 {
            if fft_minus_46[bin_position] < 1.0 / 64.0
                || fft_minus_46[bin_position] < fft_minus_49[bin_position - 1]
            {
                continue;
            }
            let mut max_neighbor = 0.0f32;
            for &offset in &[-10i32, -7, -4, -3, 1, 2, 5, 8] {
                max_neighbor = max_neighbor
                    .max(fft_minus_49[(bin_position as i32 + offset) as usize]);
            }
            if fft_minus_46[bin_position] <= max_neighbor {
                continue;
            }
            let mut max_adjacent = max_neighbor;
            for other_offset in [
                -53i32, -45, 165, 172, 179, 186, 193, 200, 214, 221, 228, 235, 242, 249,
            ] {
                let other_fft = &self.spread_outputs[((self.spread_outputs_index as i32
                    + other_offset)
                    & 255) as usize];
                max_adjacent = max_adjacent.max(other_fft[bin_position - 1]);
            }
            if fft_minus_46[bin_position] <= max_adjacent {
                continue;
            }

            let fft_pass_number = self.spread_count - 46;
            let peak_magnitude = fft_minus_46[bin_position].ln().max(1.0 / 64.0) * 1477.3 + 6144.0;
            let peak_before =
                fft_minus_46[bin_position - 1].ln().max(1.0 / 64.0) * 1477.3 + 6144.0;
            let peak_after =
                fft_minus_46[bin_position + 1].ln().max(1.0 / 64.0) * 1477.3 + 6144.0;
            let variation_1 = peak_magnitude * 2.0 - peak_before - peak_after;
            if variation_1 <= 0.0 || !variation_1.is_finite() {
                continue;
            }
            let variation_2 = (peak_after - peak_before) * 32.0 / variation_1;
            let corrected_bin = bin_position as i32 * 64 + variation_2 as i32;
            if corrected_bin < 0 || corrected_bin > u16::MAX as i32 {
                continue;
            }
            let corrected_peak_frequency_bin = corrected_bin as u16;
            let frequency_hz =
                corrected_peak_frequency_bin as f32 * (16000.0 / 2.0 / 1024.0 / 64.0);
            let band = match frequency_hz as i32 {
                250..=519 => FrequencyBand::_250_520,
                520..=1449 => FrequencyBand::_520_1450,
                1450..=3499 => FrequencyBand::_1450_3500,
                3500..=5500 => FrequencyBand::_3500_5500,
                _ => continue,
            };
            self.signature.frequency_band_to_sound_peaks[band as usize].push(FrequencyPeak {
                fft_pass_number,
                peak_magnitude: peak_magnitude as u16,
                corrected_peak_frequency_bin,
            });
        }
    }
}

fn pseudo_uuid() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let seed = nanos
        ^ (std::process::id() as u64).rotate_left(17)
        ^ COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e3779b97f4a7c15);
    format!(
        "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
        seed as u32,
        (seed >> 32) as u16,
        (seed >> 48) as u16 & 0x0fff,
        (seed.rotate_left(23) as u16) & 0x0fff,
        seed.rotate_left(41) & 0x0000_ffff_ffff_ffff
    )
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

async fn request(client: &Client, signature: &DecodedSignature) -> Result<Value> {
    let uri = signature.encode_to_uri()?;
    let timestamp = now_ms();
    let sample_ms = (signature.number_samples as f32 / SAMPLE_RATE as f32 * 1000.0).round() as u64;
    let body = json!({
        "geolocation": { "altitude": 300, "latitude": 45, "longitude": 2 },
        "signature": {
            "samplems": sample_ms,
            "timestamp": timestamp,
            "uri": uri,
        },
        "timestamp": timestamp,
        "timezone": "Europe/Paris",
    });
    let url = format!(
        "{SHAZAM_URL}/{}/{}{SHAZAM_QUERY}",
        pseudo_uuid().to_uppercase(),
        pseudo_uuid()
    );
    let response = client
        .post(&url)
        .header("User-Agent", USER_AGENT)
        .header("Content-Language", "en_US")
        .json(&body)
        .send()
        .await
        .context("请求 Shazam 失败")?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        bail!("Shazam HTTP {status}: {}", text.chars().take(160).collect::<String>());
    }
    response.json::<Value>().await.context("解析 Shazam 响应失败")
}

fn album_from_sections(track: &Value) -> Option<String> {
    let sections = track.get("sections")?.as_array()?;
    for section in sections {
        if section.get("type").and_then(Value::as_str) != Some("SONG") {
            continue;
        }
        let metadata = section.get("metadata")?.as_array()?;
        for item in metadata {
            if item.get("title").and_then(Value::as_str) == Some("Album") {
                return item.get("text").and_then(Value::as_str).map(str::to_string);
            }
        }
    }
    None
}

fn parse_response(value: &Value, used_ms: i64) -> Option<Match> {
    let track = value.get("track")?;
    let title = track.get("title")?.as_str()?.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let artist = track
        .get("subtitle")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let track_key = track
        .get("key")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| title.clone());
    let cover_url = track
        .pointer("/images/coverart")
        .and_then(Value::as_str)
        .map(str::to_string);
    let matches = value.get("matches").and_then(Value::as_array);
    let mut offset_sec: Option<f64> = None;
    if let Some(items) = matches {
        let mut fallback = None;
        for item in items {
            let Some(offset) = item.get("offset").and_then(Value::as_f64) else {
                continue;
            };
            let id_matches = item
                .get("id")
                .map(|id| id.as_str().map(str::to_string).unwrap_or_else(|| id.to_string()))
                .is_some_and(|id| id == track_key);
            if id_matches {
                offset_sec = Some(offset);
                break;
            }
            if fallback.is_none() {
                fallback = Some(offset);
            }
        }
        offset_sec = offset_sec.or(fallback);
    }
    let play_offset_ms = offset_sec
        .filter(|offset| offset.is_finite() && *offset >= 0.0)
        .map(|offset| (offset * 1000.0).round() as i64 + used_ms);
    let score = value
        .pointer("/matches/0/score")
        .and_then(Value::as_f64);
    Some(Match {
        provider: "shazam".into(),
        track_id: track_key,
        title,
        artist,
        album: album_from_sections(track),
        cover_url,
        duration_ms: None,
        play_offset_ms,
        score,
    })
}

/// 识别一段 16k 单声道音频（由调用方双声道下混/重采样好）。
pub async fn identify_16k(client: &Client, samples_16k: &[f32]) -> Result<Option<Match>> {
    if samples_16k.len() < SAMPLE_RATE as usize {
        bail!("Shazam 需要至少 1 秒音频");
    }
    let slice = if samples_16k.len() > MAX_SECONDS * SAMPLE_RATE as usize {
        &samples_16k[samples_16k.len() - MAX_SECONDS * SAMPLE_RATE as usize..]
    } else {
        samples_16k
    };
    let peak = slice.iter().fold(0.0f32, |acc, sample| acc.max(sample.abs()));
    // 系统音量偏低时 FFT 峰值过不了指纹阈值，先按峰值归一到 0.9 再算签名。
    let normalized: Vec<f32> = if peak > 1e-4 {
        slice.iter().map(|sample| sample / peak * 0.9).collect()
    } else {
        slice.to_vec()
    };
    let signature = SignatureGenerator::make_signature(&normalized);
    let value = request(client, &signature).await?;
    let used_ms = (slice.len() as f32 / SAMPLE_RATE as f32 * 1000.0).round() as i64;
    Ok(parse_response(&value, used_ms))
}

/// 识别原始采样率单声道 PCM。
pub async fn identify(
    client: &Client,
    pcm: &[f32],
    sample_rate: u32,
) -> Result<Option<Match>> {
    let samples_16k = resample::resample_linear(pcm, sample_rate, SAMPLE_RATE);
    identify_16k(client, &samples_16k).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_uri_has_valid_header_and_crc() {
        let samples = vec![0.25f32; SAMPLE_RATE as usize * 2];
        let signature = SignatureGenerator::make_signature(&samples);
        let binary = signature.encode_to_binary().expect("encode");
        assert_eq!(&binary[0..4], &0xcafe2580u32.to_le_bytes());
        assert_eq!(&binary[12..16], &0x94119c00u32.to_le_bytes());
        let mut hasher = Hasher::new();
        hasher.update(&binary[8..]);
        assert_eq!(&binary[4..8], &hasher.finalize().to_le_bytes());
        let uri = signature.encode_to_uri().expect("uri");
        assert!(uri.starts_with(DATA_URI_PREFIX));
    }

    #[test]
    fn parses_shazam_track_and_offset() {
        let value = json!({
            "track": {
                "key": "12345",
                "title": "インドラ",
                "subtitle": "麻枝准",
                "images": { "coverart": "https://example.com/cover.jpg" },
                "sections": [{
                    "type": "SONG",
                    "metadata": [{ "title": "Album", "text": "Indra" }]
                }]
            },
            "matches": [{ "id": "12345", "offset": 42.5, "score": 0.9 }]
        });
        let matched = parse_response(&value, 6000).expect("match");
        assert_eq!(matched.title, "インドラ");
        assert_eq!(matched.artist, "麻枝准");
        assert_eq!(matched.album.as_deref(), Some("Indra"));
        assert_eq!(matched.play_offset_ms, Some(48_500));
        assert_eq!(matched.provider, "shazam");
    }
}