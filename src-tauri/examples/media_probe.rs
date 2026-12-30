//! 调试工具：打印当前系统媒体会话，并可用现有歌词服务匹配当前歌曲。

use inlaylyric::lyrics::LyricsService;
use inlaylyric::media::{to_match, MediaService};
use inlaylyric::settings;

fn main() {
    let service = MediaService::new();
    let sessions = service.sessions();
    println!("sessions: {}", sessions.len());
    for item in &sessions {
        println!("{}", serde_json::to_string(item).unwrap_or_default());
    }
    let Some(current) = service.snapshot() else {
        println!("selected: none");
        return;
    };
    println!("selected: {}", serde_json::to_string(&current).unwrap_or_default());
    println!("match: {}", serde_json::to_string(&to_match(&current)).unwrap_or_default());
    println!(
        "thumbnail: {:?}",
        service.thumbnail_for(&current).map(|url| url.len())
    );
    if std::env::args().any(|a| a == "--lyrics") {
        let settings = settings::load();
        let lyrics = LyricsService::open_default().expect("open lyrics cache");
        let client = reqwest::Client::new();
        let targets = if std::env::args().any(|a| a == "--all") {
            sessions.clone()
        } else {
            vec![current.clone()]
        };
        for target in targets {
            let matched = to_match(&target);
            let result = tauri::async_runtime::block_on(lyrics.fetch(&client, &settings, &matched));
            match result {
                Some(result) => println!(
                    "[{}] lyrics: source={} lines={} has_trans={} has_roman={} cover={:?} first={:?}",
                    target.client,
                    result.source,
                    result.lines.len(),
                    result.has_trans,
                    result.has_roman,
                    result.cover_url,
                    result.lines.first().map(|l| &l.text)
                ),
                None => println!("[{}] lyrics: none", target.client),
            }
        }
    }
}