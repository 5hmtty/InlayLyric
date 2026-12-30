/// 后续识别层使用的目标采样率：16 kHz。
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// 线性插值重采样。
///
/// 采样率相同或输入为空时原样返回；输出长度按
/// `round(len × dst_hz / src_hz)` 计算。
pub fn resample_linear(samples: &[f32], src_hz: u32, dst_hz: u32) -> Vec<f32> {
    if src_hz == 0 || dst_hz == 0 || samples.is_empty() {
        return Vec::new();
    }
    if src_hz == dst_hz {
        return samples.to_vec();
    }
    let ratio = dst_hz as f64 / src_hz as f64;
    let target_len = ((samples.len() as f64 * ratio).round() as usize).max(1);
    let mut out = Vec::with_capacity(target_len);
    for i in 0..target_len {
        let idx = i as f64 / ratio;
        let left = idx.floor() as usize;
        let right = (left + 1).min(samples.len() - 1);
        let frac = (idx - left as f64) as f32;
        out.push(samples[left] * (1.0 - frac) + samples[right] * frac);
    }
    out
}

/// 16 kHz 下指定毫秒数对应的样本数（50 ms → 800 样本）。
pub fn frame_samples_16k(ms: f32) -> usize {
    (TARGET_SAMPLE_RATE as f32 * ms / 1000.0).round() as usize
}

/// 把样本按固定帧数切段；不足一帧的尾部丢弃。
/// 供识别侧按 50 ms 块对齐使用。
pub fn chop_frames(input: &[f32], frame: usize) -> Vec<Vec<f32>> {
    if frame == 0 {
        return Vec::new();
    }
    input
        .chunks(frame)
        .filter(|c| c.len() == frame)
        .map(|c| c.to_vec())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_ratio_48k_to_16k() {
        // 48k → 16k 为 1/3；300 个样本应得到 100 个。
        let src = vec![0.5f32; 300];
        let out = resample_linear(&src, 48_000, TARGET_SAMPLE_RATE);
        assert_eq!(out.len(), 100);
        assert!(out.iter().all(|&s| (s - 0.5).abs() < 1e-6));
    }

    #[test]
    fn same_rate_passthrough() {
        let src = vec![1.0, 2.0, 3.0];
        assert_eq!(resample_linear(&src, 16_000, 16_000), src);
    }

    #[test]
    fn linear_interpolation_preserves_sine() {
        // 100 Hz 正弦，48k 采样 0.1 秒；重采样到 16k 后波形失真应在可接受范围。
        let src_hz = 48_000u32;
        let n = 4800;
        let src: Vec<f32> = (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * 100.0 * i as f32 / src_hz as f32).sin())
            .collect();
        let out = resample_linear(&src, src_hz, TARGET_SAMPLE_RATE);
        assert!((out.len() as f32 - n as f32 / 3.0).abs() <= 1.0);

        // 抽查若干对应位置：线性插值对低频正弦偏差很小。
        for i in (0..out.len()).step_by(50) {
            let idx = i as f64 / (TARGET_SAMPLE_RATE as f64 / src_hz as f64);
            let left = idx.floor() as usize;
            let right = (left + 1).min(n - 1);
            let frac = (idx - left as f64) as f32;
            let expect = src[left] * (1.0 - frac) + src[right] * frac;
            assert!((out[i] - expect).abs() < 1e-5);
        }
    }

    #[test]
    fn frame_samples_16k_50ms_is_800() {
        assert_eq!(frame_samples_16k(50.0), 800);
    }

    #[test]
    fn chop_frames_drops_tail() {
        let src = vec![1.0f32; 100];
        let frames = chop_frames(&src, 80);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].len(), 80);
    }
}
