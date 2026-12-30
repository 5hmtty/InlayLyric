//! 专辑封面主色提取：用于桌面歌词「跟随封面」配色。

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine;
use reqwest::Client;

const COVER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36";
const COVER_REFERER: &str = "https://music.163.com/";

/// 下载封面并提取主色，结果按 URL 缓存；取不到时返回 None。
pub async fn fetch_accent(
    client: &Client,
    url: Option<&str>,
    cache: &Mutex<HashMap<String, Option<[u8; 3]>>>,
) -> Option<[u8; 3]> {
    let url = url.filter(|u| !u.is_empty())?;
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(url) {
            return *hit;
        }
    }
    let rgb = if url.starts_with("data:image/") {
        accent_from_data_url(url)
    } else {
        download_bytes(client, url).await.and_then(|bytes| accent_from_bytes(&bytes))
    };
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 256 {
            guard.clear();
        }
        guard.insert(url.to_string(), rgb);
    }
    rgb
}

fn accent_from_data_url(url: &str) -> Option<[u8; 3]> {
    let (_, payload) = url.split_once(";base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(payload).ok()?;
    accent_from_bytes(&bytes)
}

async fn download_bytes(client: &Client, url: &str) -> Option<Vec<u8>> {
    let sep = if url.contains('?') { '&' } else { '?' };
    let target = format!("{url}{sep}param=128y128");
    let resp = client
        .get(target)
        .header(reqwest::header::USER_AGENT, COVER_USER_AGENT)
        .header(reqwest::header::REFERER, COVER_REFERER)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    Some(resp.bytes().await.ok()?.to_vec())
}

/// 把封面缩到 64×64，按 24 个色相桶统计鲜艳像素的加权平均主色。
pub fn accent_from_bytes(data: &[u8]) -> Option<[u8; 3]> {
    let img = image::load_from_memory(data).ok()?;
    let small = img.resize_to_fill(64, 64, image::imageops::FilterType::Triangle).to_rgb8();
    let mut buckets: [[f64; 4]; 24] = [[0.0; 4]; 24];
    for pixel in small.pixels() {
        let [r, g, b] = pixel.0;
        let (hue, sat, val) = rgb_to_hsv(r, g, b);
        if sat < 0.18 || val < 0.15 {
            continue;
        }
        let weight = sat.powf(1.4) * (0.3 + val);
        let bucket = ((hue * 24.0) as usize) % 24;
        let acc = &mut buckets[bucket];
        acc[0] += weight;
        acc[1] += r as f64 * weight;
        acc[2] += g as f64 * weight;
        acc[3] += b as f64 * weight;
    }
    let best = buckets.iter().max_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal))?;
    if best[0] <= 0.0 {
        return None;
    }
    let total = best[0];
    Some([
        (best[1] / total).round().clamp(0.0, 255.0) as u8,
        (best[2] / total).round().clamp(0.0, 255.0) as u8,
        (best[3] / total).round().clamp(0.0, 255.0) as u8,
    ])
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let sat = if max <= 0.0 { 0.0 } else { delta / max };
    if delta <= 0.0 {
        return (0.0, sat, max);
    }
    let hue = if max == rf {
        ((gf - bf) / delta).rem_euclid(6.0)
    } else if max == gf {
        (bf - rf) / delta + 2.0
    } else {
        (rf - gf) / delta + 4.0
    } / 6.0;
    (hue, sat, max)
}

#[cfg(test)]
mod tests {
    use super::rgb_to_hsv;

    #[test]
    fn pure_red_has_expected_hsv() {
        let (h, s, v) = rgb_to_hsv(255, 0, 0);
        assert!((h - 0.0).abs() < 1e-6);
        assert!((s - 1.0).abs() < 1e-6);
        assert!((v - 1.0).abs() < 1e-6);
    }
}