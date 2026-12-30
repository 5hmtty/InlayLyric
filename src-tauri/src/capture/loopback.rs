//! WASAPI loopback（系统声音回环）采集。

use anyhow::Context;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_E_DEVICE_INVALIDATED, IAudioCaptureClient, IAudioClient, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{
    KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};

use super::devices;

/// 判断错误是否为「设备失效」（`AUDCLNT_E_DEVICE_INVALIDATED`），例如输出设备被拔掉、
/// 默认设备被切换、端点被禁用。
pub fn is_device_lost(err: &anyhow::Error) -> bool {
    err.chain().any(|e| {
        e.downcast_ref::<windows::core::Error>()
            .map(|we| we.code() == AUDCLNT_E_DEVICE_INVALIDATED)
            .unwrap_or(false)
    })
}

/// 校验 mix format 必须是 32 位 IEEE float，返回 `(声道数, 采样率)`。
fn check_float_format(fmt: *const WAVEFORMATEX) -> anyhow::Result<(usize, u32)> {
    unsafe {
        // WAVEFORMATEX / WAVEFORMATEXTENSIBLE 是 packed(1) 布局，字段必须先整结构
        // read_unaligned 拷到本地再访问，避免形成未对齐引用。
        let ex = std::ptr::read_unaligned(fmt);
        let tag = ex.wFormatTag as u32;
        let channels = ex.nChannels as usize;
        let sample_rate = ex.nSamplesPerSec;
        let bits = ex.wBitsPerSample;

        let is_float = if tag == WAVE_FORMAT_IEEE_FLOAT {
            bits == 32
        } else if tag == WAVE_FORMAT_EXTENSIBLE {
            let ext = std::ptr::read_unaligned(fmt as *const WAVEFORMATEXTENSIBLE);
            let sub = ext.SubFormat;
            let ext_bits = ext.Format.wBitsPerSample;
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && ext_bits == 32
        } else {
            false
        };

        if !is_float {
            anyhow::bail!(
                "unsupported mix format: tag={:#06x}, bits={} (expected 32-bit IEEE float)",
                tag,
                bits
            );
        }
        if channels == 0 {
            anyhow::bail!("mix format reports 0 channels");
        }
        Ok((channels, sample_rate))
    }
}

/// 把一段交错排列的多声道样本混成单声道（取前两声道平均，单声道直接透传）。
pub(crate) fn mix_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels == 0 {
        return Vec::new();
    }
    let frames = interleaved.len() / channels;
    let used = channels.min(2);
    (0..frames)
        .map(|frame| {
            let mut acc = 0.0f32;
            for c in 0..used {
                acc += interleaved[frame * channels + c];
            }
            acc / used as f32
        })
        .collect()
}

/// 静音包补零：生成 `frames` 个单声道零样本。
pub(crate) fn silent_mono(frames: usize) -> Vec<f32> {
    vec![0.0f32; frames]
}

struct CoTaskMemGuard(*mut core::ffi::c_void);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0));
            }
        }
    }
}

/// 把采集客户端当前累积的包全部取完，混成单声道 f32。
///
/// 静音包（`AUDCLNT_BUFFERFLAGS_SILENT=0x2`）按零样本处理；
/// `GetBuffer` / `ReleaseBuffer` 严格配对。
fn poll_mono(capture: &IAudioCaptureClient, channels: usize) -> anyhow::Result<Vec<f32>> {
    let mut out = Vec::new();
    unsafe {
        loop {
            let n = capture.GetNextPacketSize()?;
            if n == 0 {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;
            capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let frames = frames as usize;
            if frames > 0 && !data.is_null() {
                if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) == 0 {
                    let slice =
                        std::slice::from_raw_parts(data as *const f32, frames * channels);
                    out.extend_from_slice(&mix_mono(slice, channels));
                } else {
                    out.extend_from_slice(&silent_mono(frames));
                }
            }
            capture.ReleaseBuffer(frames as u32)?;
        }
    }
    Ok(out)
}

/// 一个 WASAPI loopback 采集流（共享模式 + 回环标志）。
pub struct LoopbackCapture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    sample_rate: u32,
    label: String,
}

impl LoopbackCapture {
    /// 在指定输出端点上打开回环流；`device` 为端点名称或 ID，`None` / 空串用系统默认渲染端点。
    pub fn open(device: Option<&str>) -> anyhow::Result<Self> {
        let (dev, label) = devices::pick_output_device(device)?;
        unsafe {
            let client: IAudioClient = dev
                .Activate(CLSCTX_ALL, None)
                .context("failed to activate IAudioClient")?;
            let fmt = client.GetMixFormat().context("GetMixFormat failed")?;
            let _fmt_guard = CoTaskMemGuard(fmt.cast());
            let (channels, sample_rate) = check_float_format(fmt)?;

            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    0,
                    0,
                    fmt,
                    None,
                )
                .context("Initialize(loopback) failed")?;
            drop(_fmt_guard);

            let capture = client
                .GetService::<IAudioCaptureClient>()
                .context("failed to get IAudioCaptureClient")?;
            client.Start().context("Start failed")?;

            Ok(Self {
                client,
                capture,
                channels,
                sample_rate,
                label,
            })
        }
    }

    /// mix format 采样率（设备原采样率，重采样前使用）。
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// mix format 声道数（混单声道前）。
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// 实际使用的端点标签（回退默认端点时会注明原因）。
    pub fn device_label(&self) -> &str {
        &self.label
    }

    /// 取走当前累积的全部包，混成单声道 f32；无数据时返回空 Vec。
    pub fn poll(&mut self) -> anyhow::Result<Vec<f32>> {
        poll_mono(&self.capture, self.channels)
    }

    /// 停止流。
    pub fn stop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

impl Drop for LoopbackCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_mono_averages_channels() {
        // 两声道交错：帧0 = (1, 3) → 2.0；帧1 = (-1, -1) → -1.0
        let interleaved = [1.0f32, 3.0, -1.0, -1.0];
        let mono = mix_mono(&interleaved, 2);
        assert_eq!(mono, vec![2.0f32, -1.0]);
    }

    #[test]
    fn mix_mono_single_channel_passthrough() {
        let mono = mix_mono(&[0.25, -0.5, 0.75], 1);
        assert_eq!(mono, vec![0.25f32, -0.5, 0.75]);
    }

    #[test]
    fn mix_mono_uses_front_left_and_right_only() {
        // 四声道交错：帧0 = (0.4, 0.2, 1.0, -1.0) → 前两声道平均 0.3
        let interleaved = [0.4f32, 0.2, 1.0, -1.0];
        assert_eq!(mix_mono(&interleaved, 4), vec![0.3f32]);
    }

    #[test]
    fn silent_mono_is_zero_filled() {
        assert_eq!(silent_mono(4), vec![0.0f32; 4]);
    }
}
