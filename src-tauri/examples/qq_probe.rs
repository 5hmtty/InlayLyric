//! 调试工具：录一段系统声音并调用 QQ 音乐识曲，对照播放器当前进度检查偏移。
//! 运行：cargo run --example qq_probe -- 6

use std::time::{Duration, Instant};

use inlaylyric::capture::loopback::LoopbackCapture;
use inlaylyric::capture::resample;
use inlaylyric::media::MediaService;
use inlaylyric::recognize::qq;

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
    let seconds: u64 = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(6);
    let media = MediaService::new();
    print_now(&media, "before");
    let mut cap = LoopbackCapture::open(None)?;
    let rate = cap.sample_rate();
    let mut pcm = Vec::new();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_millis(20));
        pcm.extend(cap.poll()?);
    }
    cap.stop();
    print_now(&media, "captured");
    let samples_16k = resample::resample_linear(&pcm, rate, 16_000);
    let client = reqwest::Client::new();
    let result = tauri::async_runtime::block_on(qq::identify_16k(&client, &samples_16k));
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