//! 听歌识曲。

pub mod acrcloud;
pub mod audd;
pub mod netease;
pub mod netease_fp;
pub mod qq;
pub mod rate_limit;
pub mod shazam;
pub mod switch_detector;

use serde::{Deserialize, Serialize};

/// 识别结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Match {
    pub provider: String,
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub duration_ms: Option<i64>,
    /// 样本末尾在歌曲中的位置（毫秒）。
    pub play_offset_ms: Option<i64>,
    pub score: Option<f64>,
}

impl Match {
    /// 缓存键：源:曲目 id。
    pub fn key(&self) -> String {
        format!("{}:{}", self.provider, self.track_id)
    }
}

/// 把单声道浮点 PCM 编码为 16bit WAV，供第三方识曲接口上传。
pub fn pcm16_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav
}