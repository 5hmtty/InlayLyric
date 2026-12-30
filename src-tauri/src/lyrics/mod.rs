//! 歌词：LRC 解析、多源获取、缓存。

pub mod cache;
pub mod lrclib;
pub mod lrc;
pub mod netease;
pub mod qq;
pub mod service;

pub use lrc::Line;
pub use service::{LyricResult, LyricsService};