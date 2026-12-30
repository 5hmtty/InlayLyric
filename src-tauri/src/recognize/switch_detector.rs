//! 切歌检测：只用本地音频特征判断直播 BGM 是否换歌，不联网、不调接口。
//!
//! - 路径 A「空档后恢复」：音乐停顿后重新响起，且前后音色不像同一首。
//! - 路径 B「连续音乐里内容突变」：持续有音乐时比较前后两段的频带能量分布，
//!   连续 2 次不相似才确认切歌。
//! - 两条路径都要求新歌连续播放至少 3 秒后才触发识别。

use std::sync::OnceLock;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use serde::Serialize;

use crate::capture::resample::resample_linear;

pub const ANALYSIS_SR: u32 = 16_000;
const WIN: usize = 2048;
const HOP: usize = 512;
const SPEC_BINS: usize = WIN / 2 + 1;
const CHROMA_FMIN: f64 = 55.0;
const CHROMA_FMAX: f64 = 2000.0;
const BAND_EDGES: [f64; 8] = [40.0, 120.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
const N_BANDS: usize = 7;

/// 绝对响度下限仅用来排除数字静音；实际门限按当前窗口响度自适应，
/// 避免用户把系统音量调低后整段音乐都被判成 not_music。
const ACTIVE_RMS: f32 = 0.00005;
const RELATIVE_ACTIVE_RMS: f32 = 0.06;
const TONAL_FRAME_MIN: f32 = 0.20;
const TOTAL_TONAL_MIN: f32 = 0.24;
const MIN_SEG_SECONDS: f32 = 0.8;
const TAIL_MUSIC_SECONDS: f32 = 0.6;
const MERGE_GAP_SECONDS: f32 = 0.24;
const MIN_INPUT_SECONDS: f32 = 3.2;
const BEFORE_SECONDS: f32 = 2.5;
const RECENT_SECONDS: f32 = 2.5;
const SIM_THRESHOLD: f32 = 0.74;
const CONFIRM_STREAK: i32 = 2;
const RESUME_GAP_SECONDS: f32 = 1.2;
const RESUME_PREV_MIN_SECONDS: f32 = 0.5;
const RESUME_SIM_MAX: f32 = 0.93;
/// 新歌开始后至少连续播放这么久才触发重新识别，避免切歌瞬间过早识别。
const MIN_RECOGNIZE_DELAY_SECONDS: f32 = 3.0;
const COOLDOWN_SECONDS: f64 = 30.0;
const TRACK_COOLDOWN_SECONDS: f64 = 10.0;
const MAX_COOLDOWN_SECONDS: f64 = 120.0;

const HOP_S: f32 = HOP as f32 / ANALYSIS_SR as f32;

/// 一次切歌检测的判定结果。
#[derive(Debug, Clone, Default, Serialize)]
pub struct SwitchVerdict {
    pub trigger: bool,
    pub reason: String,
    pub similarity: f32,
    pub tonal: f32,
    pub streak: i32,
    pub gap: f32,
    pub mode: String,
    /// 新歌/新内容已经连续播放的时长（秒），用于切歌后只采边界后的音频。
    pub new_age: f32,
}

impl SwitchVerdict {
    fn reason(reason: &str) -> Self {
        Self { reason: reason.into(), similarity: 1.0, ..Default::default() }
    }
}

struct Mappings {
    chroma_bin: Vec<Option<usize>>,
    band_bin: Vec<Option<usize>>,
    window: Vec<f32>,
}

fn mappings() -> &'static Mappings {
    static MAPS: OnceLock<Mappings> = OnceLock::new();
    MAPS.get_or_init(|| {
        let mut chroma_bin = vec![None; SPEC_BINS];
        let mut band_bin = vec![None; SPEC_BINS];
        for (k, chroma_slot) in chroma_bin.iter_mut().enumerate() {
            let freq = k as f64 * ANALYSIS_SR as f64 / WIN as f64;
            if (CHROMA_FMIN..=CHROMA_FMAX).contains(&freq) && freq > 0.0 {
                let midi = 69.0 + 12.0 * (freq / 440.0).log2();
                let pc = (midi + 0.5).floor() as i32;
                *chroma_slot = Some(pc.rem_euclid(12) as usize);
            }
        }
        for (k, band_slot) in band_bin.iter_mut().enumerate() {
            let freq = k as f64 * ANALYSIS_SR as f64 / WIN as f64;
            if freq <= 0.0 {
                continue;
            }
            for b in 0..N_BANDS {
                if freq >= BAND_EDGES[b] && freq < BAND_EDGES[b + 1] {
                    *band_slot = Some(b);
                    break;
                }
            }
        }
        let window = (0..WIN)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (WIN as f32 - 1.0)).cos())
            .collect();
        Mappings { chroma_bin, band_bin, window }
    })
}

/// 一段音频在切歌检测特征下的统计，用于日志排查音量/音乐性门限问题。
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct AudioStats {
    pub rms_median: f32,
    pub rms_p90: f32,
    pub tonal_median: f32,
    pub tonal_p90: f32,
    pub active_ratio: f32,
}

fn percentile(values: &[f32], p: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    sorted[((sorted.len() - 1) as f32 * p).round() as usize]
}

fn active_rms_gate(rms: &[f32]) -> f32 {
    (percentile(rms, 0.9) * RELATIVE_ACTIVE_RMS).max(ACTIVE_RMS)
}

pub fn audio_stats(pcm: &[f32], sr: u32) -> AudioStats {
    let x = if sr == ANALYSIS_SR { pcm.to_vec() } else { resample_linear(pcm, sr, ANALYSIS_SR) };
    let feat = frame_features(&x);
    if feat.rms.is_empty() {
        return AudioStats::default();
    }
    let gate = active_rms_gate(&feat.rms);
    let active = (0..feat.rms.len())
        .filter(|&i| feat.rms[i] > gate && feat.tonal[i] >= TONAL_FRAME_MIN)
        .count();
    AudioStats {
        rms_median: percentile(&feat.rms, 0.5),
        rms_p90: percentile(&feat.rms, 0.9),
        tonal_median: percentile(&feat.tonal, 0.5),
        tonal_p90: percentile(&feat.tonal, 0.9),
        active_ratio: active as f32 / feat.rms.len() as f32,
    }
}

struct FrameFeatures {
    rms: Vec<f32>,
    tonal: Vec<f32>,
    band: Vec<[f32; N_BANDS]>,
    times: Vec<f32>,
}

fn frame_features(input: &[f32]) -> FrameFeatures {
    if input.len() < WIN {
        return FrameFeatures {
            rms: Vec::new(),
            tonal: Vec::new(),
            band: Vec::new(),
            times: Vec::new(),
        };
    }
    let maps = mappings();
    let n_frames = 1 + (input.len() - WIN) / HOP;
    let mut rms = Vec::with_capacity(n_frames);
    let mut tonal = Vec::with_capacity(n_frames);
    let mut band = Vec::with_capacity(n_frames);
    let mut times = Vec::with_capacity(n_frames);

    let mut planner = FftPlanner::<f32>::new();
    let fft: std::sync::Arc<dyn Fft<f32>> = planner.plan_fft_forward(WIN);
    let mut buf = vec![Complex32::new(0.0, 0.0); WIN];
    for f in 0..n_frames {
        let base = f * HOP;
        let frame = &input[base..base + WIN];
        let sq: f32 = frame.iter().map(|v| v * v).sum();
        rms.push((sq / WIN as f32).sqrt());
        for i in 0..WIN {
            buf[i] = Complex32::new(frame[i] * maps.window[i], 0.0);
        }
        fft.process(&mut buf);
        let mut chroma = [0.0f32; 12];
        let mut bands = [0.0f32; N_BANDS];
        for (k, slot) in buf.iter().take(SPEC_BINS).enumerate() {
            let power = slot.re * slot.re + slot.im * slot.im;
            if let Some(pc) = maps.chroma_bin[k] {
                chroma[pc] += power;
            }
            if let Some(b) = maps.band_bin[k] {
                bands[b] += power;
            }
        }
        let max_chroma = chroma.iter().copied().fold(0.0f32, f32::max);
        let sum_chroma: f32 = chroma.iter().sum();
        tonal.push(max_chroma / (sum_chroma + 1e-12));
        band.push(bands);
        times.push(((f * HOP) as f32 + WIN as f32 / 2.0) / ANALYSIS_SR as f32);
    }
    FrameFeatures { rms, tonal, band, times }
}

#[derive(Clone)]
struct Summary {
    band: [f32; N_BANDS],
    tonal: f32,
}

fn band_vector(feat: &FrameFeatures, frames: &[usize]) -> [f32; N_BANDS] {
    let mut mean = [0.0f32; N_BANDS];
    if frames.is_empty() {
        return mean;
    }
    for &idx in frames {
        let raw = feat.band[idx];
        let mut vec = [0.0f32; N_BANDS];
        let mut norm_sq = 0.0f32;
        for b in 0..N_BANDS {
            let v = raw[b].max(0.0).sqrt();
            vec[b] = v;
            norm_sq += v * v;
        }
        let norm = norm_sq.sqrt() + 1e-12;
        for b in 0..N_BANDS {
            mean[b] += vec[b] / norm;
        }
    }
    let count = frames.len() as f32;
    let mut norm_sq = 0.0f32;
    for b in 0..N_BANDS {
        mean[b] /= count;
        norm_sq += mean[b] * mean[b];
    }
    let norm = norm_sq.sqrt() + 1e-12;
    for b in 0..N_BANDS {
        mean[b] /= norm;
    }
    mean
}

fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) * 0.5
    }
}

fn summarize(feat: &FrameFeatures, frames: &[usize]) -> Summary {
    let band = band_vector(feat, frames);
    let mut tonal_values: Vec<f32> = frames.iter().map(|&i| feat.tonal[i]).collect();
    Summary { band, tonal: median(&mut tonal_values) }
}

/// 从尾部向前找与当前尾段音色相似的连续帧，估算“新内容已经持续多久”。
fn content_age_seconds(feat: &FrameFeatures, frames: &[usize], tail: &Summary) -> f32 {
    let Some(&last) = frames.last() else {
        return 0.0;
    };
    let mut start = last;
    for &idx in frames.iter().rev() {
        let band = band_vector(feat, &[idx]);
        let sim: f32 = (0..N_BANDS).map(|i| band[i] * tail.band[i]).sum();
        if sim < SIM_THRESHOLD {
            break;
        }
        start = idx;
    }
    (feat.times[last] - feat.times[start]).max(0.0) + HOP_S
}

fn band_sim(a: &Summary, b: &Summary) -> f32 {
    let mut dot = 0.0f32;
    for i in 0..N_BANDS {
        dot += a.band[i] * b.band[i];
    }
    dot
}

fn find_runs(mask: &[bool], merge_gap: usize) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    let mut prev = 0usize;
    for (i, &on) in mask.iter().enumerate() {
        if !on {
            continue;
        }
        match start {
            None => {
                start = Some(i);
                prev = i;
            }
            Some(_) if i - prev <= merge_gap + 1 => prev = i,
            Some(s) => {
                runs.push((s, prev + 1));
                start = Some(i);
                prev = i;
            }
        }
    }
    if let Some(s) = start {
        runs.push((s, prev + 1));
    }
    runs
}

fn trailing_run(mask: &[bool], merge_gap: usize) -> Option<(usize, usize)> {
    let runs = find_runs(mask, merge_gap);
    let &(a, b) = runs.last()?;
    if mask.len().saturating_sub(b) > merge_gap + 1 {
        return None;
    }
    Some((a, b))
}

/// 有状态切歌检测器：由后台监控线程独占使用。
pub struct SwitchDetector {
    threshold: f32,
    confirm: i32,
    cooldown: f64,
    track_cooldown: f64,
    resume_gap: f32,
    resume_sim_max: f32,
    streak: i32,
    cooldown_until: f64,
    false_alarms: i32,
    was_music: Option<bool>,
    gap_start: Option<f64>,
    pre_summary: Option<Summary>,
}

impl Default for SwitchDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl SwitchDetector {
    pub fn new() -> Self {
        Self {
            threshold: SIM_THRESHOLD,
            confirm: CONFIRM_STREAK,
            cooldown: COOLDOWN_SECONDS,
            track_cooldown: TRACK_COOLDOWN_SECONDS,
            resume_gap: RESUME_GAP_SECONDS,
            resume_sim_max: RESUME_SIM_MAX,
            streak: 0,
            cooldown_until: -1e9,
            false_alarms: 0,
            was_music: None,
            gap_start: None,
            pre_summary: None,
        }
    }

    pub fn reset(&mut self) {
        self.streak = 0;
    }

    pub fn arm_cooldown(&mut self, now: f64) {
        self.cooldown_until = self.cooldown_until.max(now + self.cooldown);
        self.streak = 0;
    }

    pub fn note_track_started(&mut self, now: f64) {
        self.false_alarms = 0;
        self.streak = 0;
        self.cooldown_until = now + self.track_cooldown;
    }

    pub fn note_false_alarm(&mut self, now: f64) {
        self.false_alarms = (self.false_alarms + 1).min(3);
        let wait = (self.cooldown * 2f64.powi(self.false_alarms)).min(MAX_COOLDOWN_SECONDS);
        self.cooldown_until = self.cooldown_until.max(now + wait);
        self.streak = 0;
    }

    pub fn cooldown_left(&self, now: f64) -> f64 {
        (self.cooldown_until - now).max(0.0)
    }

    pub fn analyze(&mut self, pcm: &[f32], sr: u32, now: f64) -> SwitchVerdict {
        let x = if sr == ANALYSIS_SR { pcm.to_vec() } else { resample_linear(pcm, sr, ANALYSIS_SR) };
        if x.len() < (MIN_INPUT_SECONDS * ANALYSIS_SR as f32) as usize {
            self.streak = 0;
            return SwitchVerdict::reason("too_short");
        }
        if now < self.cooldown_until {
            return SwitchVerdict::reason("cooldown");
        }
        self.analyze_inner(&x, now)
    }

    fn analyze_inner(&mut self, x: &[f32], now: f64) -> SwitchVerdict {
        let feat = frame_features(x);
        let n = feat.rms.len();
        if n == 0 {
            self.streak = 0;
            return SwitchVerdict::reason("too_short");
        }
        let rms_gate = active_rms_gate(&feat.rms);
        let mask: Vec<bool> = (0..n)
            .map(|i| feat.rms[i] > rms_gate && feat.tonal[i] >= TONAL_FRAME_MIN)
            .collect();
        let merge_gap = ((MERGE_GAP_SECONDS / HOP_S).round() as usize).max(1);
        let min_len = ((MIN_SEG_SECONDS / HOP_S).round() as usize).max(4);
        let tr = trailing_run(&mask, merge_gap);
        let tail_dur = tr.map(|(a, b)| (b - a) as f32 * HOP_S).unwrap_or(0.0);
        if tr.is_none() || tail_dur < TAIL_MUSIC_SECONDS {
            if self.was_music == Some(true) {
                self.gap_start = Some(now);
            }
            self.was_music = Some(false);
            self.streak = 0;
            return SwitchVerdict::reason("not_music");
        }
        let (a, b) = tr.unwrap();
        let fr: Vec<usize> = (a..b).filter(|&i| mask[i]).collect();
        let Some(&last_idx) = fr.last() else {
            self.streak = 0;
            return SwitchVerdict::reason("not_music");
        };
        let end_t = feat.times[last_idx];
        let recent_fr: Vec<usize> = fr.iter().copied().filter(|&i| feat.times[i] >= end_t - RECENT_SECONDS).collect();
        let tail = summarize(&feat, &recent_fr);

        if self.was_music != Some(true) {
            let resumed = self.was_music == Some(false) && self.gap_start.is_some();
            let gap = if resumed { self.estimate_gap(&feat, &mask, a, now, merge_gap) } else { 0.0 };
            let prev = self.pre_summary.clone();
            let sim = prev.as_ref().map(|p| band_sim(p, &tail)).unwrap_or(0.0);
            let switched = resumed && gap >= self.resume_gap && (prev.is_none() || sim < self.resume_sim_max);
            if switched && tail_dur < MIN_RECOGNIZE_DELAY_SECONDS {
                // 新歌还没连续播放满 3 秒：保留上一首特征和空档起点，下一轮继续判断。
                return SwitchVerdict {
                    similarity: sim,
                    tonal: tail.tonal,
                    gap,
                    mode: "resume".into(),
                    reason: "resume_waiting".into(),
                    ..Default::default()
                };
            }
            self.was_music = Some(true);
            self.gap_start = None;
            self.streak = 0;
            self.pre_summary = Some(tail.clone());
            if resumed && gap >= self.resume_gap {
                if prev.is_none() || sim < self.resume_sim_max {
                    self.arm_cooldown(now);
                    return SwitchVerdict {
                        trigger: true,
                        reason: "resumed".into(),
                        similarity: sim,
                        tonal: tail.tonal,
                        streak: 0,
                        gap,
                        mode: "resume".into(),
                        new_age: tail_dur,
                    };
                }
                return SwitchVerdict {
                    similarity: sim,
                    tonal: tail.tonal,
                    gap,
                    mode: "resume".into(),
                    reason: "resume_same".into(),
                    ..Default::default()
                };
            }
            return SwitchVerdict {
                similarity: 1.0,
                tonal: tail.tonal,
                gap,
                reason: "baseline".into(),
                ..Default::default()
            };
        }

        self.pre_summary = Some(tail.clone());
        if tail_dur >= 2.0 * MIN_SEG_SECONDS + 0.2 {
            let recent_span = RECENT_SECONDS.min(tail_dur / 2.0);
            let split_t = end_t - recent_span;
            let before_fr: Vec<usize> = fr
                .iter()
                .copied()
                .filter(|&i| feat.times[i] < split_t && feat.times[i] >= split_t - BEFORE_SECONDS)
                .collect();
            if before_fr.len() >= min_len && recent_fr.len() >= min_len {
                let before = summarize(&feat, &before_fr);
                let tonal = before.tonal.min(tail.tonal);
                if tonal >= TOTAL_TONAL_MIN {
                    let sim = band_sim(&before, &tail);
                    if sim < self.threshold {
                        self.streak += 1;
                        let new_age = content_age_seconds(&feat, &fr, &tail);
                        let trigger = self.streak >= self.confirm
                            && new_age >= MIN_RECOGNIZE_DELAY_SECONDS;
                        if trigger {
                            self.streak = 0;
                            self.arm_cooldown(now);
                        }
                        return SwitchVerdict {
                            trigger,
                            reason: "changed".into(),
                            similarity: sim,
                            tonal,
                            streak: self.streak,
                            gap: 0.0,
                            mode: "content".into(),
                            new_age,
                        };
                    }
                    self.streak = 0;
                    return SwitchVerdict {
                        similarity: sim,
                        tonal,
                        reason: "similar".into(),
                        mode: "content".into(),
                        ..Default::default()
                    };
                }
            }
        }
        self.streak = 0;
        SwitchVerdict { tonal: tail.tonal, reason: "insufficient".into(), ..Default::default() }
    }

    fn estimate_gap(&self, feat: &FrameFeatures, mask: &[bool], new_start: usize, now: f64, merge_gap: usize) -> f32 {
        let runs = find_runs(&mask[..new_start.min(mask.len())], merge_gap);
        if let Some(&(_, e)) = runs.iter().filter(|(s, e)| (*e - *s) as f32 * HOP_S >= RESUME_PREV_MIN_SECONDS).last() {
            let prev_end = e.saturating_sub(1);
            if new_start < feat.times.len() && prev_end < feat.times.len() {
                return (feat.times[new_start] - feat.times[prev_end]).max(0.0);
            }
        }
        if let Some(start) = self.gap_start {
            return ((now - start) as f32).max(0.0);
        }
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD_CHORDS: [[f32; 3]; 4] = [
        [261.6, 329.6, 392.0],
        [293.7, 370.0, 440.0],
        [220.0, 261.6, 329.6],
        [246.9, 311.1, 392.0],
    ];
    const NEW_CHORDS: [[f32; 3]; 4] = [
        [880.0, 1108.0, 1318.0],
        [988.0, 1244.0, 1480.0],
        [784.0, 988.0, 1175.0],
        [880.0, 1046.0, 1318.0],
    ];

    fn synth_music(seconds: f32, chords: &[[f32; 3]; 4], bright: bool) -> Vec<f32> {
        let sr = ANALYSIS_SR as f32;
        let n = (seconds * sr) as usize;
        let mut out = vec![0.0f32; n];
        let beat = 0.5f32;
        let mut k = 0usize;
        while (k as f32) * beat < seconds {
            let chord = &chords[k % chords.len()];
            let i0 = (k as f32 * beat * sr) as usize;
            let i1 = n.min(((k as f32 + 1.0) * beat * sr) as usize);
            for i in i0..i1 {
                let tt = (i - i0) as f32 / sr;
                let mut s = 0.0f32;
                for &f in chord {
                    let phase = 2.0 * std::f32::consts::PI * f * tt;
                    s += if bright { phase.sin().signum() } else { phase.sin() };
                }
                out[i] += s / chord.len() as f32 * (-tt * if bright { 6.0 } else { 1.5 }).exp() * 0.10;
            }
            k += 1;
        }
        if bright {
            let mut a = 123456789u32;
            let hits = (seconds / 0.125) as usize;
            for j in 0..hits {
                let i0 = (j as f32 * 0.125 * sr) as usize;
                let i1 = n.min(i0 + (0.04 * sr) as usize);
                for i in i0..i1 {
                    a = a.wrapping_mul(1664525).wrapping_add(1013904223);
                    let noise = (a as f32 / u32::MAX as f32) - 0.5;
                    out[i] += noise * (-((i - i0) as f32) / sr * 80.0).exp() * 0.05;
                }
            }
        }
        out
    }

    fn scan(stream: &[f32]) -> Vec<(f32, SwitchVerdict)> {
        let mut det = SwitchDetector::new();
        let win = 5.4f32;
        let sr = ANALYSIS_SR as f32;
        let dur = stream.len() as f32 / sr;
        let mut t = win + 0.2;
        let mut trig = Vec::new();
        while t <= dur - 0.05 {
            let i0 = ((t - win) * sr) as usize;
            let i1 = (t * sr) as usize;
            let v = det.analyze(&stream[i0..i1], ANALYSIS_SR, t as f64);
            if v.trigger {
                trig.push((t, v));
            }
            t += 0.8;
        }
        trig
    }

    #[test]
    fn same_song_continuous_no_trigger() {
        let stream = synth_music(30.0, &OLD_CHORDS, false);
        assert!(scan(&stream).is_empty());
    }

    #[test]
    fn quiet_music_still_triggers() {
        let quiet: Vec<f32> = synth_music(30.0, &OLD_CHORDS, false).iter().map(|v| v * 0.005).collect();
        let stats = audio_stats(&quiet, ANALYSIS_SR);
        assert!(stats.rms_p90 < 0.001, "rms should be far below old fixed threshold: {}", stats.rms_p90);
        assert!(stats.active_ratio > 0.9, "active={}", stats.active_ratio);

        let mut stream = quiet.clone();
        stream.extend(synth_music(30.0, &NEW_CHORDS, true).iter().map(|v| v * 0.005));
        assert_eq!(scan(&stream).len(), 1);
    }

    #[test]
    fn silence_is_not_music() {
        let stats = audio_stats(&vec![0.0; ANALYSIS_SR as usize * 5], ANALYSIS_SR);
        assert_eq!(stats.active_ratio, 0.0);
        let mut det = SwitchDetector::new();
        let verdict = det.analyze(&vec![0.0; ANALYSIS_SR as usize * 5], ANALYSIS_SR, 10.0);
        assert_eq!(verdict.reason, "not_music");
    }

    #[test]
    fn short_input_is_ignored() {
        let mut det = SwitchDetector::new();
        assert_eq!(det.analyze(&vec![0.0; 1000], ANALYSIS_SR, 10.0).reason, "too_short");
        assert_eq!(det.analyze(&vec![0.0; 96_000], 48_000, 10.0).reason, "too_short");
    }

    #[test]
    fn gapless_cut_triggers_once() {
        let mut stream = synth_music(30.0, &OLD_CHORDS, false);
        stream.extend(synth_music(30.0, &NEW_CHORDS, true));
        let trig = scan(&stream);
        assert_eq!(trig.len(), 1);
        let (t, v) = &trig[0];
        assert_eq!(v.reason, "changed");
        assert_eq!(v.mode, "content");
        assert!(*t >= 33.0 && *t <= 40.0, "t={t}");
        assert!(v.similarity < 0.74, "sim={}", v.similarity);
    }

    #[test]
    fn gap_then_new_song_triggers_on_resume() {
        let mut stream = synth_music(25.0, &OLD_CHORDS, false);
        stream.extend(std::iter::repeat(0.0).take(ANALYSIS_SR as usize * 2));
        stream.extend(synth_music(25.0, &NEW_CHORDS, true));
        let trig = scan(&stream);
        assert_eq!(trig.len(), 1);
        let (t, v) = &trig[0];
        assert_eq!(v.reason, "resumed");
        assert_eq!(v.mode, "resume");
        assert!(*t >= 30.0 && *t <= 31.0, "t={t}");
        assert!(v.gap > 1.2, "gap={}", v.gap);
    }

    #[test]
    fn gap_then_same_song_does_not_trigger() {
        let mut stream = synth_music(25.0, &OLD_CHORDS, false);
        stream.extend(std::iter::repeat(0.0).take(ANALYSIS_SR as usize * 2));
        stream.extend(synth_music(25.0, &OLD_CHORDS, false));
        assert!(scan(&stream).is_empty());
    }

    #[test]
    fn cooldown_and_backoff() {
        let mut det = SwitchDetector::new();
        det.arm_cooldown(100.0);
        let v = det.analyze(&vec![0.0; (5.4 * ANALYSIS_SR as f32) as usize], ANALYSIS_SR, 110.0);
        assert_eq!(v.reason, "cooldown");
        assert!((det.cooldown_left(110.0) - 20.0).abs() < 1e-6);
        det.note_false_alarm(200.0);
        assert_eq!(det.false_alarms, 1);
        assert!((det.cooldown_left(200.0) - 60.0).abs() < 1e-6);
        det.note_false_alarm(200.0);
        assert!((det.cooldown_left(200.0) - 120.0).abs() < 1e-6);
        det.note_track_started(400.0);
        assert_eq!(det.false_alarms, 0);
        assert!((det.cooldown_left(400.0) - 10.0).abs() < 1e-6);
        det.arm_cooldown(500.0);
        det.cooldown_until = 620.0;
        det.note_track_started(505.0);
        assert!((det.cooldown_left(505.0) - 10.0).abs() < 1e-6);
    }
}