//! 网易云听歌识曲的 afp 指纹算法（标准库 + rustfft + aes + flate2）。
//!
//! 指纹算法移植自 NeteaseCloudMusic-Audio-Recognize-Reverse（GPL-3.0），见仓库 NOTICE.md。

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes128;
use anyhow::{bail, Result};
use base64::Engine;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use std::io::Write;
use std::sync::OnceLock;

pub const FP_RATE: u32 = 8_000;
const FFT_LEN: usize = 2048;
const HOP: usize = 160;
const SPEC_BINS: usize = FFT_LEN / 2 + 1;
const FREQ_LO: usize = 25;
const FREQ_HI: usize = 1024;
const BAND_BINS: usize = FREQ_HI - FREQ_LO;
const NMS_FREQ_RAD: usize = 30;
const NMS_TIME_RAD: usize = 8;
const FILTER_FREQ: usize = 10;
const FILTER_TIME: usize = 5;
const EPS: f32 = 1.119209287026024e-06;
const AES_KEY: [u8; 16] = *b"4B97221F27F02907";
const VER: &[u8] = b"hyai_1.2.0_client_1.0.0";

/// 端点可接受的 duration 秒数。
const BUCKETS: [i32; 7] = [2, 3, 4, 6, 9, 12, 15];
const TOLERANCE: f64 = 1.0;
const MAX_SECONDS: f64 = 16.0;

/// 送检时长规整结果。
#[derive(Debug, Clone, PartialEq)]
pub struct LengthChoice {
    pub used: f64,
    pub form: i32,
    pub action: &'static str,
}

/// 指纹计算摘要。
#[derive(Debug, Clone)]
pub struct FpInfo {
    pub duration: i32,
    pub used: f64,
    pub action: &'static str,
    pub peaks: usize,
}

/// 把任意片段长度规整到端点可接受的 (使用时长, 表单 duration, 动作)。
pub fn choose_length(seconds: f64) -> Result<LengthChoice> {
    if seconds < 1.0 {
        bail!("音频太短，至少 1 秒（建议 1.5 秒以上）");
    }
    let mut best = 0;
    let mut best_diff = f64::INFINITY;
    for &b in &BUCKETS {
        let d = (b as f64 - seconds).abs();
        if d <= TOLERANCE && d <= best_diff {
            best = b;
            best_diff = d;
        }
    }
    if best != 0 {
        return Ok(LengthChoice { used: seconds, form: best, action: "keep" });
    }
    if seconds > MAX_SECONDS {
        return Ok(LengthChoice {
            used: MAX_SECONDS,
            form: *BUCKETS.last().unwrap(),
            action: "truncate",
        });
    }

    let mut lower = 0;
    let mut lower_target = 0.0;
    let mut upper = 0;
    let mut upper_target = 0.0;
    for &b in &BUCKETS {
        let bf = b as f64;
        if bf + TOLERANCE < seconds {
            lower = b;
            lower_target = bf + TOLERANCE;
        }
        if upper == 0 && bf - TOLERANCE > seconds {
            upper = b;
            upper_target = bf - TOLERANCE;
        }
    }
    if lower == 0 || upper == 0 {
        return Ok(LengthChoice {
            used: MAX_SECONDS,
            form: *BUCKETS.last().unwrap(),
            action: "truncate",
        });
    }
    if upper_target - seconds <= seconds - lower_target {
        Ok(LengthChoice { used: upper_target, form: upper, action: "pad" })
    } else {
        Ok(LengthChoice { used: lower_target, form: lower, action: "truncate" })
    }
}

/// 从 offset_sec 起取 n 个 8k 采样，超出末尾补零。
pub fn resample_at(pcm: &[f32], sample_rate: u32, offset_sec: f64, n: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; n];
    let sr = sample_rate as f64;
    let step = sr / FP_RATE as f64;
    let start = offset_sec * sr;
    let len = pcm.len() as i64;

    for (i, slot) in out.iter_mut().enumerate() {
        let pos = start + i as f64 * step;
        let k = pos as i64;
        if k < 0 || k >= len {
            continue;
        }
        let frac = (pos - k as f64) as f32;
        let val = pcm[k as usize];
        if k + 1 < len {
            *slot = val * (1.0 - frac) + pcm[k as usize + 1] * frac;
        } else {
            *slot = val;
        }
    }
    out
}

fn hamming_window() -> &'static [f32] {
    static WIN: OnceLock<Vec<f32>> = OnceLock::new();
    WIN.get_or_init(|| {
        (0..FFT_LEN)
            .map(|i| {
                let v = 0.54 - 0.46 * (2.0 * std::f32::consts::PI * i as f32 / (FFT_LEN - 1) as f32).cos();
                v
            })
            .collect()
    })
}

/// 功率谱：frames × SPEC_BINS（行主序，每帧 1025 个频点）。
pub fn spectrogram(pcm8k: &[f32]) -> Result<Vec<f32>> {
    if pcm8k.len() < FFT_LEN {
        bail!("audio too short");
    }
    let frames = 1 + (pcm8k.len() - FFT_LEN) / HOP;
    let win = hamming_window();
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_LEN);
    let mut buf: Vec<Complex32> = vec![Complex32::new(0.0, 0.0); FFT_LEN];
    let mut power = vec![0.0f32; frames * SPEC_BINS];

    for f in 0..frames {
        let base = f * HOP;
        for i in 0..FFT_LEN {
            buf[i] = Complex32::new(pcm8k[base + i] * win[i], 0.0);
        }
        fft.process(&mut buf);
        let row = &mut power[f * SPEC_BINS..(f + 1) * SPEC_BINS];
        for (b, slot) in row.iter_mut().enumerate() {
            let c = buf[b];
            *slot = c.re * c.re + c.im * c.im;
        }
    }
    Ok(power)
}

/// 指纹峰：(bin, frame, log_level)，按 (frame, bin) 排序。
pub fn extract_peaks(power: &[f32], frames: usize) -> Vec<(u32, u32, f32)> {
    // mat[b][f]：7 频带之外取 log 幅度并去均值
    let mut mat = vec![0.0f32; BAND_BINS * frames];
    let mut sum = 0.0f64;
    for b in 0..BAND_BINS {
        for f in 0..frames {
            let p = power[f * SPEC_BINS + b + FREQ_LO] as f64;
            let amp = p.sqrt() as f32;
            let v = amp.max(EPS).ln();
            mat[b * frames + f] = v;
            sum += v as f64;
        }
    }
    let mean = (sum / (BAND_BINS * frames) as f64) as f32;
    for v in mat.iter_mut() {
        *v -= mean;
    }

    // 3x3 局部极大
    let mut is_peak = vec![false; BAND_BINS * frames];
    for b in 0..BAND_BINS {
        for f in 0..frames {
            let c = mat[b * frames + f];
            let mut greater = false;
            for db in -1i32..=1 {
                for df in -1i32..=1 {
                    if db == 0 && df == 0 {
                        continue;
                    }
                    let nb = b as i32 + db;
                    let nf = f as i32 + df;
                    if nb < 0 || nb >= BAND_BINS as i32 || nf < 0 || nf >= frames as i32 {
                        continue;
                    }
                    if mat[nb as usize * frames + nf as usize] > c {
                        greater = true;
                    }
                }
            }
            is_peak[b * frames + f] = !greater;
        }
    }

    // 逐频带收集候选峰（命中后跳一帧）
    let mut cand: Vec<(usize, usize, f32)> = Vec::new();
    for b in 0..BAND_BINS {
        let mut f = 0usize;
        while f < frames {
            if is_peak[b * frames + f] {
                cand.push((b, f, mat[b * frames + f]));
                f += 2;
            } else {
                f += 1;
            }
        }
    }

    // 积分图
    let iw = frames + 1;
    let mut ii = vec![0.0f64; (BAND_BINS + 1) * iw];
    for b in 0..BAND_BINS {
        for f in 0..frames {
            ii[(b + 1) * iw + (f + 1)] = mat[b * frames + f] as f64
                + ii[b * iw + (f + 1)]
                + ii[(b + 1) * iw + f]
                - ii[b * iw + f];
        }
    }
    let rect_mean = |b0: usize, b1: usize, f0: usize, f1: usize| -> f64 {
        let total = ii[b1 * iw + f1] - ii[b0 * iw + f1] - ii[b1 * iw + f0] + ii[b0 * iw + f0];
        total / ((b1 - b0) * (f1 - f0)) as f64
    };

    // 邻域均值过滤
    let mut filtered: Vec<(usize, usize, f32)> = Vec::new();
    for (b, f, c) in cand {
        if c <= 0.0 {
            continue;
        }
        let b0 = b.saturating_sub(FILTER_FREQ);
        let b1 = (b + FILTER_FREQ + 1).min(BAND_BINS);
        let f0 = f.saturating_sub(FILTER_TIME);
        let f1 = (f + FILTER_TIME + 1).min(frames);
        let m = rect_mean(b0, b1, f0, f1);
        if m > 2.0 || (c as f64 - m) > 1.0 {
            filtered.push((b, f, c));
        }
    }

    // 竞争抑制
    let mut survived: Vec<(u32, u32, f32)> = Vec::new();
    for (b, f, c) in filtered {
        let b0 = b.saturating_sub(NMS_FREQ_RAD);
        let b1 = (b + NMS_FREQ_RAD + 1).min(BAND_BINS);
        let f0 = f.saturating_sub(NMS_TIME_RAD);
        let f1 = (f + NMS_TIME_RAD + 1).min(frames);
        let mut beaten = false;
        'nms: for bb in b0..b1 {
            for ff in f0..f1 {
                if mat[bb * frames + ff] > c {
                    beaten = true;
                    break 'nms;
                }
            }
        }
        if !beaten {
            survived.push(((b + FREQ_LO) as u32, f as u32, c));
        }
    }
    survived.sort_by_key(|&(b, f, _)| (f, b));
    survived
}

fn build_plaintext(peaks: &[(u32, u32, f32)], duration: f32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(VER.len() as u32).to_le_bytes());
    out.extend_from_slice(VER);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0.0f32.to_le_bytes());
    out.extend_from_slice(&duration.to_le_bytes());
    out.extend_from_slice(b"FPVER");
    out.extend_from_slice(&(VER.len() as u32).to_le_bytes());
    out.extend_from_slice(VER);
    out.extend_from_slice(b"Peak");
    out.extend_from_slice(&(peaks.len() as u32).to_le_bytes());
    for &(b, f, v) in peaks {
        out.extend_from_slice(&b.to_le_bytes());
        out.extend_from_slice(&f.to_le_bytes());
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn encrypt_plaintext(plain: &[u8]) -> Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::new(6));
    enc.write_all(plain)?;
    let mut data = enc.finish()?;
    let pad = 16 - data.len() % 16;
    data.extend(std::iter::repeat(pad as u8).take(pad));

    let cipher = Aes128::new(GenericArray::from_slice(&AES_KEY));
    for chunk in data.chunks_exact_mut(16) {
        cipher.encrypt_block(GenericArray::from_mut_slice(chunk));
    }
    Ok(data)
}

/// 解密指纹（测试用）。
pub fn decrypt_fingerprint(raw: &[u8]) -> Result<Vec<u8>> {
    let cipher = Aes128::new(GenericArray::from_slice(&AES_KEY));
    let mut data = raw.to_vec();
    for chunk in data.chunks_exact_mut(16) {
        cipher.decrypt_block(GenericArray::from_mut_slice(chunk));
    }
    let pad = *data.last().unwrap_or(&0) as usize;
    if pad == 0 || pad > 16 {
        bail!("invalid padding");
    }
    data.truncate(data.len() - pad);
    let mut dec = flate2::read::ZlibDecoder::new(&data[..]);
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut dec, &mut out)?;
    Ok(out)
}

/// 对单声道 float32 PCM 取前 seconds 秒做指纹。
pub fn fingerprint_pcm(pcm: &[f32], sample_rate: u32, seconds: f32) -> Result<(String, i32, FpInfo)> {
    let avail = pcm.len() as f64 / sample_rate as f64;
    let choice = choose_length((seconds as f64).min(avail))?;
    let n8 = (choice.used * FP_RATE as f64).round() as usize;
    let pcm8 = resample_at(pcm, sample_rate, 0.0, n8);
    let frames = 1 + (pcm8.len().saturating_sub(FFT_LEN)) / HOP;
    let power = spectrogram(&pcm8)?;
    let peaks = extract_peaks(&power, frames);
    let duration = pcm8.len() as f32 / FP_RATE as f32;
    let plain = build_plaintext(&peaks, duration);
    let encrypted = encrypt_plaintext(&plain)?;
    let raw = base64::engine::general_purpose::STANDARD.encode(encrypted);
    let info = FpInfo {
        duration: choice.form,
        used: choice.used,
        action: choice.action,
        peaks: peaks.len(),
    };
    Ok((raw, choice.form, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOLDEN_PEAKS: [(u32, u32); 16] = [
        (25, 8), (25, 26), (25, 44), (25, 62), (25, 80), (25, 98), (25, 116), (25, 134),
        (25, 152), (25, 169), (25, 187), (25, 205), (25, 223), (25, 241), (25, 259), (25, 277),
    ];

    fn parse_plain(pt: &[u8]) -> Vec<(u32, u32, f32)> {
        let pos = pt.windows(4).position(|w| w == b"Peak").unwrap() + 4;
        let n = u32::from_le_bytes(pt[pos..pos + 4].try_into().unwrap()) as usize;
        let mut out = Vec::with_capacity(n);
        for k in 0..n {
            let i = pos + 4 + k * 12;
            let b = u32::from_le_bytes(pt[i..i + 4].try_into().unwrap());
            let f = u32::from_le_bytes(pt[i + 4..i + 8].try_into().unwrap());
            let v = f32::from_le_bytes(pt[i + 8..i + 12].try_into().unwrap());
            out.push((b, f, v));
        }
        out
    }

    #[test]
    fn sine_matches_golden_peaks() {
        let pcm: Vec<f32> = (0..48_000 * 6)
            .map(|i| ((i as f64 * 0.01).sin() * 0.5) as f32)
            .collect();
        let (raw, form, info) = fingerprint_pcm(&pcm, 48_000, 6.0).unwrap();
        assert_eq!(form, 6);
        assert_eq!(info.peaks, 16);
        let bytes = base64::engine::general_purpose::STANDARD.decode(raw).unwrap();
        let plain = decrypt_fingerprint(&bytes).unwrap();
        let recs = parse_plain(&plain);
        let got: Vec<(u32, u32)> = recs.iter().map(|&(b, f, _)| (b, f)).collect();
        assert_eq!(got, GOLDEN_PEAKS);
        assert_eq!(plain.len(), 271);
        assert!(plain.windows(VER.len()).any(|w| w == VER));
    }

    #[test]
    fn choose_length_cases() {
        assert_eq!(choose_length(6.0).unwrap(), LengthChoice { used: 6.0, form: 6, action: "keep" });
        assert_eq!(choose_length(5.4).unwrap().form, 6);
        assert_eq!(choose_length(8.0).unwrap().form, 9);
        assert_eq!(choose_length(20.0).unwrap().form, 15);
        let c = choose_length(7.5).unwrap();
        assert_eq!(c.action, "pad");
        assert_eq!(c.used, 8.0);
        let c = choose_length(7.4).unwrap();
        assert_eq!(c.action, "truncate");
        assert_eq!(c.used, 7.0);
        assert!(choose_length(0.5).is_err());
    }
}