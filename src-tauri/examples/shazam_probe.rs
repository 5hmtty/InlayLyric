//! 调试工具：录 6 秒系统声音并调用 Shazam 识别，对照播放器当前进度检查偏移。
//! 运行：cargo run --example shazam_probe

use std::time::{Duration, Instant};

use inlaylyric::capture::loopback::LoopbackCapture;
use inlaylyric::capture::resample;
use inlaylyric::media::MediaService;
use inlaylyric::recognize::shazam;

fn print_now(service: &MediaService, label: &str) {
    match service.snapshot() {
        Some(item) => println!(
            "{label}: {} - {} position_ms={:?} playing={}",
            item.title, item.artist, item.position_ms, item.playing
        ),
        None => println!("{label}: none"),
    }
}

fn main() -> anyhow::Result<()> {
    let media = MediaService::new();
    print_now(&media, "before");
    let mut cap = LoopbackCapture::open(None)?;
    let rate = cap.sample_rate();
    let mut pcm = Vec::new();
    let seconds: u64 = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(12);
    println!("recording {seconds}s...");
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_millis(20));
        pcm.extend(cap.poll()?);
    }
    cap.stop();
    let captured_ms = started.elapsed().as_millis() as i64;
    print_now(&media, "captured");
    let rms = (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len().max(1) as f32).sqrt();
    let peak = pcm.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
    println!("pcm_len={} rms={rms:.5} peak={peak:.5}", pcm.len());
    let samples_16k = resample::resample_linear(&pcm, rate, 16_000);
    println!(
        "captured_ms={captured_ms} samples_16k={} secs={:.2}",
        samples_16k.len(),
        samples_16k.len() as f32 / 16_000.0
    );
    let client = reqwest::Client::new();
    let result = tauri::async_runtime::block_on(shazam::identify_16k(&client, &samples_16k));
    print_now(&media, "responded");
    match result {
        Ok(Some(matched)) => println!(
            "match: {}",
            serde_json::to_string(&matched).unwrap_or_default()
        ),
        Ok(None) => println!("no match"),
        Err(error) => println!("error: {error:#}"),
    }
    Ok(())
}