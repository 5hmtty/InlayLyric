// 本机探测：列出输出设备，打开默认输出回环跑约 2 秒，
// 打印设备标签 / 采样率 / 声道数 / 包数 / 样本数 / RMS / 峰值。
//
// 运行：cargo run --example loopback_probe

use std::time::{Duration, Instant};

use inlaylyric::capture::devices;
use inlaylyric::capture::loopback::LoopbackCapture;
use inlaylyric::capture::resample;
use inlaylyric::capture::ring::RingBuffer;

fn main() -> anyhow::Result<()> {
    println!("== 输出设备列表 ==");
    let devices = devices::list_output_devices();
    if devices.is_empty() {
        println!("  （未枚举到活动输出端点）");
    }
    for d in &devices {
        println!("  - [{}] {} (default={})", d.id, d.name, d.is_default);
    }

    let mut cap = LoopbackCapture::open(None)?;
    println!();
    println!("设备: {}", cap.device_label());
    println!("采样率: {} Hz", cap.sample_rate());
    println!("声道数: {}", cap.channels());

    let ring = RingBuffer::new(cap.sample_rate(), 2.0);
    let mut packets = 0usize;
    let mut total = 0usize;
    let mut rms_sum = 0.0f64;
    let mut peak = 0.0f32;

    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
        let samples = cap.poll()?;
        if samples.is_empty() {
            continue;
        }
        packets += 1;
        total += samples.len();
        for &s in &samples {
            rms_sum += (s as f64) * (s as f64);
            peak = peak.max(s.abs());
        }
        ring.push(&samples);
    }
    cap.stop();

    println!();
    println!("包数: {packets}");
    println!("样本数: {total}");
    if total > 0 {
        let rms = (rms_sum / total as f64).sqrt();
        println!("RMS: {rms:.6}");
        println!("峰值: {peak:.6}");
    } else {
        println!("RMS: n/a");
        println!("峰值: n/a");
        println!(
            "注: 2 秒内未收到任何包。WASAPI loopback 在渲染端完全静音 / 无声音播放时可能不给包，"
        );
        println!("    这是已知边界，不是采集接口报错；打开流 / Initialize / Start / GetService 均已成功。");
    }

    // 演示 16k 重采样长度换算。
    let recent = ring.recent_seconds(2.0);
    let resampled = resample::resample_linear(&recent, cap.sample_rate(), resample::TARGET_SAMPLE_RATE);
    println!(
        "重采样到 16 kHz: 原 {} 样本 → {} 样本",
        recent.len(),
        resampled.len()
    );
    Ok(())
}
