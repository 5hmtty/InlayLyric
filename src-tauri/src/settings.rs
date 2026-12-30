//! 应用设置：默认值、读写与存储路径。

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 用户设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // 识别
    pub recognizer: String,
    pub sample_seconds: f32,
    pub capture_rate: u32,
    pub lyrics_sources: Vec<String>,
    pub lyrics_source_order: Vec<String>,
    pub recognize_order: Vec<String>,
    pub acr_access_key: String,
    pub acr_access_secret: String,
    pub acr_host: String,
    pub audd_token: String,
    pub netease_recognize_enabled: bool,
    pub shazam_enabled: bool,
    pub qq_recognize_enabled: bool,
    pub acrcloud_recognize_enabled: bool,
    pub audd_recognize_enabled: bool,

    // 显示
    pub offset_ms: i32,
    pub device: String,
    /// 歌词来源：recognize 仅直播听歌识别；media 仅外部播放器；auto 外部播放器优先。
    pub lyric_source: String,

    // 桌面歌词
    pub desk_lyrics: bool,
    pub desk_locked: bool,
    pub desk_x: i32,
    pub desk_y: i32,
    pub desk_style: String,
    pub desk_color: String,
    pub desk_scale: f32,
    pub desk_opacity: f32,
    pub desk_align: String,
    pub desk_vertical: bool,
    pub desk_words: bool,
    pub desk_still: bool,
    pub desk_motion: String,
    pub desk_font: String,
    pub desk_trans: bool,
    pub desk_roman: bool,
    pub desk_next: bool,

    // 任务栏歌词条
    pub taskbar_lyrics: bool,
    pub taskbar_style: String,
    pub taskbar_pos: String,
    /// 垂直对齐：center（任务栏居中）或 icons（对齐图标中线）。
    pub taskbar_valign: String,
    /// 自定义位置占任务栏可移动行程的比例（0..1）。
    pub taskbar_custom_ratio: f32,
    pub taskbar_width: f32,
    pub taskbar_height: f32,
    /// 字号占高度的百分比（档位：30/34/38/42/46）。
    pub taskbar_font_pct: f32,
    /// 由高度与百分比推导出的字号像素。
    pub taskbar_font: f32,
    pub taskbar_font_family: String,
    pub taskbar_motion: String,
    pub taskbar_opacity: f32,
    pub taskbar_show_icon: bool,
    pub taskbar_text_center: bool,
    pub taskbar_sub: String,
    /// 实验项：黑玻璃静态底座 orig/a/b/c。
    pub taskbar_glass_base: String,
    /// 实验项：黑玻璃识曲光预设 rich/sleek/comet。
    pub taskbar_glass_rec: String,
    /// 实验项：白瓷静态本体 orig/opt/raised。
    pub taskbar_ceramic_base: String,
    /// 实验项：白瓷识曲光 text/sheen。
    pub taskbar_ceramic_rec: String,
    /// 实验项：黑玻璃字色 orig/pearl/pure/silver/custom。
    pub taskbar_glass_text: String,
    /// 实验项：白瓷字色 orig/graphite/ink/soft/custom。
    pub taskbar_ceramic_text: String,
    /// 质感：flat 平面 / raised 立体；按主题映射到底座字段。
    pub taskbar_texture: String,
    /// 黑玻璃自定义字色 #RRGGBB；空串表示跟随预设。
    pub taskbar_glass_text_custom: String,
    /// 白瓷自定义字色 #RRGGBB；空串表示跟随预设。
    pub taskbar_ceramic_text_custom: String,

    // 自动识别
    pub auto_recognize: bool,
    pub switch_detect: bool,
    pub smtc_trigger: bool,

    // 快捷键
    pub hotkey: String,

    // 系统
    pub autostart: bool,
    pub minimize_to_tray: bool,

    // 本地限流
    pub rate_limit_per_hour: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            recognizer: "netease".into(),
            sample_seconds: 6.0,
            capture_rate: 48_000,
            lyrics_sources: vec!["netease".into(), "qq".into(), "lrclib".into()],
            lyrics_source_order: vec!["netease".into(), "qq".into(), "lrclib".into()],
            recognize_order: vec![
                "netease".into(),
                "shazam".into(),
                "qq".into(),
                "acrcloud".into(),
                "audd".into(),
            ],
            acr_access_key: String::new(),
            acr_access_secret: String::new(),
            acr_host: "identify-cn-north-1.acrcloud.cn".into(),
            audd_token: String::new(),
            netease_recognize_enabled: true,
            shazam_enabled: true,
            qq_recognize_enabled: true,
            acrcloud_recognize_enabled: true,
            audd_recognize_enabled: true,

            offset_ms: 0,
            device: String::new(),
            lyric_source: "recognize".into(),

            desk_lyrics: true,
            desk_locked: false,
            desk_x: 0,
            desk_y: 0,
            desk_style: "glass".into(),
            desk_color: "cover".into(),
            desk_scale: 1.0,
            desk_opacity: 1.0,
            desk_align: "center".into(),
            desk_vertical: false,
            desk_words: false,
            desk_still: false,
            desk_motion: "roll".into(),
            desk_font: String::new(),
            desk_trans: true,
            desk_roman: true,
            desk_next: true,

            taskbar_lyrics: true,
            taskbar_style: "ceramic".into(),
            taskbar_pos: "after_icons".into(),
            taskbar_valign: "center".into(),
            taskbar_custom_ratio: 0.5,
            taskbar_width: 240.0,
            taskbar_height: 32.0,
            taskbar_font_pct: 0.0,
            taskbar_font: 12.0,
            taskbar_font_family: String::new(),
            taskbar_motion: "slide".into(),
            taskbar_opacity: 1.0,
            taskbar_show_icon: true,
            taskbar_text_center: true,
            taskbar_sub: "trans".into(),
            taskbar_glass_base: "c".into(),
            taskbar_glass_rec: "sleek".into(),
            taskbar_ceramic_base: "opt".into(),
            taskbar_ceramic_rec: "text".into(),
            taskbar_glass_text: "orig".into(),
            taskbar_ceramic_text: "orig".into(),
            taskbar_texture: "raised".into(),
            taskbar_glass_text_custom: String::new(),
            taskbar_ceramic_text_custom: String::new(),

            auto_recognize: true,
            switch_detect: true,
            smtc_trigger: true,

            hotkey: String::new(),

            autostart: false,
            minimize_to_tray: true,

            rate_limit_per_hour: 60,
        }
    }
}

pub const TASKBAR_WIDTH_TIERS: [f32; 5] = [160.0, 200.0, 240.0, 280.0, 320.0];
pub const TASKBAR_HEIGHT_TIERS: [f32; 5] = [24.0, 28.0, 32.0, 36.0, 40.0];
pub const TASKBAR_FONT_PCTS: [f32; 5] = [30.0, 34.0, 38.0, 42.0, 46.0];
pub const TASKBAR_WIDTH_RANGE: (f32, f32) = (160.0, 320.0);
pub const TASKBAR_HEIGHT_RANGE: (f32, f32) = (24.0, 40.0);
pub const TASKBAR_FONT_PX_RANGE: (f32, f32) = (11.0, 22.0);
pub const DEFAULT_LYRICS_ORDER: [&str; 3] = ["netease", "qq", "lrclib"];
pub const DEFAULT_RECOGNIZE_ORDER: [&str; 5] = ["netease", "shazam", "qq", "acrcloud", "audd"];

/// 归一化拖拽顺序：去重、过滤未知项，并补齐缺失的默认源。
pub fn normalize_source_order(input: &[String], defaults: &[&str]) -> Vec<String> {
    let mut order = Vec::with_capacity(defaults.len());
    for name in input {
        let name = name.trim();
        if defaults.contains(&name) && !order.iter().any(|existing| existing == name) {
            order.push(name.to_string());
        }
    }
    for &name in defaults {
        if !order.iter().any(|existing| existing == name) {
            order.push(name.to_string());
        }
    }
    order
}

/// 只保留默认字体、思源黑体与霞鹜文楷 Regular；旧配置里的已移除字体归为默认。
pub fn normalize_font_family(value: &str) -> String {
    match value.trim() {
        "Noto Sans SC" => "Noto Sans SC".into(),
        "LXGW WenKai GB Lite" | "LXGW WenKai GB Lite Light" => "LXGW WenKai GB Lite".into(),
        _ => String::new(),
    }
}

/// 取最接近的档位；等距时取较大档。
fn snap_tier(value: f32, tiers: &[f32]) -> f32 {
    let mut best = tiers[0];
    for &tier in tiers {
        let diff = (tier - value).abs();
        let best_diff = (best - value).abs();
        if diff < best_diff || (diff == best_diff && tier > best) {
            best = tier;
        }
    }
    best
}

/// 由高度与字号百分比计算字号像素，同时满足可读性与高度约束。
pub fn taskbar_font_px(height: f32, pct: f32) -> f32 {
    let height = height.clamp(TASKBAR_HEIGHT_RANGE.0, TASKBAR_HEIGHT_RANGE.1);
    let raw = (height * pct / 100.0).round();
    let max_font = (height - 8.0).clamp(TASKBAR_FONT_PX_RANGE.0, TASKBAR_FONT_PX_RANGE.1);
    raw.clamp(TASKBAR_FONT_PX_RANGE.0, max_font)
}

impl Settings {
    /// 识别源与歌词源顺序归一化，并让歌词启用列表与顺序保持一致。
    pub fn normalize_sources(&mut self) {
        self.lyrics_source_order =
            normalize_source_order(&self.lyrics_source_order, &DEFAULT_LYRICS_ORDER);
        self.recognize_order = normalize_source_order(&self.recognize_order, &DEFAULT_RECOGNIZE_ORDER);

        let mut enabled: Vec<&str> = Vec::new();
        for source in &self.lyrics_sources {
            let source = source.trim();
            if DEFAULT_LYRICS_ORDER.contains(&source) && !enabled.contains(&source) {
                enabled.push(source);
            }
        }
        if enabled.is_empty() {
            enabled = vec!["netease", "lrclib"];
        }
        self.lyrics_sources = self
            .lyrics_source_order
            .iter()
            .filter(|source| enabled.contains(&source.as_str()))
            .cloned()
            .collect();
    }

    /// 按拖拽顺序返回当前可用的识别源。
    pub fn enabled_recognizers(&self) -> Vec<&'static str> {
        let mut active = Vec::new();
        for name in &self.recognize_order {
            match name.as_str() {
                "netease" if self.netease_recognize_enabled => active.push("netease"),
                "shazam" if self.shazam_enabled => active.push("shazam"),
                "qq" if self.qq_recognize_enabled => active.push("qq"),
                "acrcloud"
                    if self.acrcloud_recognize_enabled
                        && !self.acr_access_key.trim().is_empty()
                        && !self.acr_access_secret.trim().is_empty() =>
                {
                    active.push("acrcloud");
                }
                "audd" if self.audd_recognize_enabled && !self.audd_token.trim().is_empty() => {
                    active.push("audd");
                }
                _ => {}
            }
        }
        active
    }

    /// 任务栏歌词条设置归一化：宽高吸附到档位，字号按百分比推导，清理非法值。
    pub fn normalize_taskbar(&mut self) {
        if !self.taskbar_width.is_finite() {
            self.taskbar_width = 240.0;
        }
        let width = self.taskbar_width.clamp(TASKBAR_WIDTH_RANGE.0, TASKBAR_WIDTH_RANGE.1);
        self.taskbar_width = snap_tier(width, &TASKBAR_WIDTH_TIERS);
        if !self.taskbar_height.is_finite() {
            self.taskbar_height = 32.0;
        }
        let height = self.taskbar_height.clamp(TASKBAR_HEIGHT_RANGE.0, TASKBAR_HEIGHT_RANGE.1);
        self.taskbar_height = snap_tier(height, &TASKBAR_HEIGHT_TIERS);
        if !self.taskbar_font_pct.is_finite() || self.taskbar_font_pct <= 0.0 {
            let old_font = if self.taskbar_font.is_finite() && self.taskbar_font > 0.0 {
                self.taskbar_font
            } else {
                15.0
            };
            self.taskbar_font_pct = snap_tier(old_font / self.taskbar_height * 100.0, &TASKBAR_FONT_PCTS);
        } else {
            let pct = self.taskbar_font_pct.clamp(30.0, 50.0);
            self.taskbar_font_pct = snap_tier(pct, &TASKBAR_FONT_PCTS);
        }
        self.taskbar_font = taskbar_font_px(self.taskbar_height, self.taskbar_font_pct);
        self.taskbar_font_family = normalize_font_family(&self.taskbar_font_family);
        if !matches!(self.taskbar_valign.as_str(), "center" | "icons") {
            self.taskbar_valign = "center".into();
        }
        if !self.taskbar_custom_ratio.is_finite() {
            self.taskbar_custom_ratio = 0.5;
        }
        self.taskbar_custom_ratio = self.taskbar_custom_ratio.clamp(0.0, 1.0);
        if !self.taskbar_opacity.is_finite() {
            self.taskbar_opacity = 1.0;
        }
        self.taskbar_opacity = self.taskbar_opacity.clamp(0.4, 1.0);
        if !matches!(self.taskbar_glass_base.as_str(), "orig" | "a" | "b" | "c") {
            self.taskbar_glass_base = "orig".into();
        }
        if !matches!(self.taskbar_glass_rec.as_str(), "rich" | "sleek" | "comet") {
            self.taskbar_glass_rec = "rich".into();
        }
        if !matches!(self.taskbar_ceramic_base.as_str(), "orig" | "opt" | "raised") {
            self.taskbar_ceramic_base = "orig".into();
        }
        if !matches!(self.taskbar_ceramic_rec.as_str(), "text" | "sheen") {
            self.taskbar_ceramic_rec = "text".into();
        }
        if !matches!(self.taskbar_glass_text.as_str(), "orig" | "pearl" | "pure" | "silver" | "custom") {
            self.taskbar_glass_text = "orig".into();
        }
        if !matches!(self.taskbar_ceramic_text.as_str(), "orig" | "graphite" | "ink" | "soft" | "custom") {
            self.taskbar_ceramic_text = "orig".into();
        }
        // 质感缺省（旧配置无此字段）时按底座推断：c / opt 视为立体，其余按平面。
        match self.taskbar_texture.as_str() {
            "" => {
                let raised = self.taskbar_glass_base == "c" || self.taskbar_ceramic_base == "opt";
                self.taskbar_texture = if raised { "raised" } else { "flat" }.into();
            }
            "flat" | "raised" => {}
            _ => self.taskbar_texture = "flat".into(),
        }
        self.taskbar_glass_text_custom = normalize_hex6(&self.taskbar_glass_text_custom);
        self.taskbar_ceramic_text_custom = normalize_hex6(&self.taskbar_ceramic_text_custom);
        if self.taskbar_glass_text == "custom" && self.taskbar_glass_text_custom.is_empty() {
            self.taskbar_glass_text = "orig".into();
        }
        if self.taskbar_ceramic_text == "custom" && self.taskbar_ceramic_text_custom.is_empty() {
            self.taskbar_ceramic_text = "orig".into();
        }
    }

    /// 返回去除 API 凭据的副本，供歌词浮窗等非设置窗口使用。
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        copy.acr_access_key.clear();
        copy.acr_access_secret.clear();
        copy.audd_token.clear();
        copy
    }
}

/// 校验 #RRGGBB 颜色；非法或空串返回空串，合法时保留原值（已去空格）。
fn normalize_hex6(value: &str) -> String {
    let v = value.trim();
    if v.len() == 7
        && v.starts_with('#')
        && v[1..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        v.to_string()
    } else {
        String::new()
    }
}

/// 数据目录：%LOCALAPPDATA%\InlayLyric。
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("InlayLyric")
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn db_path() -> PathBuf {
    data_dir().join("cache.db")
}

/// 读取设置；文件不存在或解析失败时返回默认值（损坏文件会备份为 settings.json.corrupt）。
pub fn load() -> Settings {
    let path = settings_path();
    let mut settings = match fs::read_to_string(&path) {
        Ok(text) if !text.trim().is_empty() => match serde_json::from_str(&text) {
            Ok(parsed) => parsed,
            Err(err) => {
                let backup = path.with_extension("json.corrupt");
                let _ = fs::copy(&path, &backup);
                eprintln!("settings.json 解析失败，已备份到 {}: {err}", backup.display());
                Settings::default()
            }
        },
        _ => Settings::default(),
    };
    settings.normalize_sources();
    settings.normalize_taskbar();
    settings.desk_font = normalize_font_family(&settings.desk_font);
    settings
}

/// 原子保存设置到 settings.json（先写临时文件再替换，避免崩溃截断）。
pub fn save(settings: &Settings) -> anyhow::Result<()> {
    let path = settings_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(settings)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_json_uses_defaults() {
        let s: Settings = serde_json::from_str(r#"{"device":"测试设备","offset_ms":-500}"#).unwrap();
        assert_eq!(s.device, "测试设备");
        assert_eq!(s.offset_ms, -500);
        assert_eq!(s.sample_seconds, 6.0);
        assert!(s.auto_recognize);
    }

    #[test]
    fn roundtrip_json() {
        let mut s = Settings::default();
        s.desk_style = "outline".into();
        s.switch_detect = false;
        let text = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.desk_style, "outline");
        assert!(!back.switch_detect);
    }

    #[test]
    fn taskbar_tiers_snap_and_migrate_font_pct() {
        // 旧配置：高度 34、字号 15 → 高度吸附到 36，宽度 300 吸附到 320，字号百分比吸附到 42%，字号保持 15px。
        let mut s: Settings = serde_json::from_str(
            r#"{"taskbar_height":34,"taskbar_font":15,"taskbar_width":300,"taskbar_radius":20,"taskbar_offset":120,"taskbar_custom_x":711.3}"#,
        )
        .unwrap();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_height, 36.0);
        assert_eq!(s.taskbar_width, 320.0);
        assert_eq!(s.taskbar_font_pct, 42.0);
        assert_eq!(s.taskbar_font, 15.0);
        assert_eq!(s.taskbar_custom_ratio, 0.5);
        assert_eq!(s.taskbar_opacity, 1.0);
    }

    #[test]
    fn taskbar_defaults_and_bounds() {
        let mut s = Settings::default();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_height, 32.0);
        assert_eq!(s.taskbar_width, 240.0);
        assert_eq!(s.taskbar_font_pct, 38.0);
        assert_eq!(s.taskbar_font, 12.0);

        let mut s = Settings::default();
        s.taskbar_width = 999.0;
        s.taskbar_height = 10.0;
        s.taskbar_font_pct = 46.0;
        s.taskbar_custom_ratio = 3.0;
        s.taskbar_opacity = 0.1;
        s.normalize_taskbar();
        assert_eq!(s.taskbar_width, 320.0);
        assert_eq!(s.taskbar_height, 24.0);
        assert_eq!(s.taskbar_font_pct, 46.0);
        assert_eq!(s.taskbar_font, 11.0);
        assert_eq!(s.taskbar_custom_ratio, 1.0);
        assert_eq!(s.taskbar_opacity, 0.4);

        for &h in &TASKBAR_HEIGHT_TIERS {
            for &pct in &TASKBAR_FONT_PCTS {
                let font = taskbar_font_px(h, pct);
                assert!(font >= 11.0 && font <= h - 8.0, "h={h} pct={pct} font={font}");
            }
        }
    }

    #[test]
    fn taskbar_experiment_fields_fall_back_to_defaults() {
        let mut s: Settings = serde_json::from_str(
            r#"{"taskbar_glass_base":"x","taskbar_glass_rec":"bad","taskbar_ceramic_base":"y","taskbar_ceramic_rec":"z","taskbar_glass_text":"bad","taskbar_ceramic_text":"bad"}"#,
        )
        .unwrap();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_glass_base, "orig");
        assert_eq!(s.taskbar_glass_rec, "rich");
        assert_eq!(s.taskbar_ceramic_base, "orig");
        assert_eq!(s.taskbar_ceramic_rec, "text");
        assert_eq!(s.taskbar_glass_text, "orig");
        assert_eq!(s.taskbar_ceramic_text, "orig");
        assert_eq!(s.taskbar_texture, "raised");
        assert_eq!(s.taskbar_glass_text_custom, "");
        assert_eq!(s.taskbar_ceramic_text_custom, "");

        let mut s = Settings::default();
        s.taskbar_glass_base = "c".into();
        s.taskbar_glass_rec = "comet".into();
        s.taskbar_ceramic_base = "raised".into();
        s.taskbar_ceramic_rec = "sheen".into();
        s.taskbar_glass_text = "pearl".into();
        s.taskbar_ceramic_text = "graphite".into();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_glass_base, "c");
        assert_eq!(s.taskbar_glass_rec, "comet");
        assert_eq!(s.taskbar_ceramic_base, "raised");
        assert_eq!(s.taskbar_ceramic_rec, "sheen");
        assert_eq!(s.taskbar_glass_text, "pearl");
        assert_eq!(s.taskbar_ceramic_text, "graphite");
    }

    #[test]
    fn taskbar_texture_migrates_from_legacy_base() {
        // 旧配置：glass_base=c / ceramic_base=opt 推断为立体。
        let mut s: Settings = serde_json::from_str(
            r#"{"taskbar_glass_base":"c","taskbar_ceramic_base":"opt"}"#,
        )
        .unwrap();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_texture, "raised");

        // 其余底座按平面；非法质感值回落平面。
        let mut s: Settings = serde_json::from_str(
            r#"{"taskbar_glass_base":"a","taskbar_ceramic_base":"orig","taskbar_texture":"xx"}"#,
        )
        .unwrap();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_texture, "flat");

        let mut s = Settings::default();
        s.taskbar_texture = "raised".into();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_texture, "raised");
    }

    #[test]
    fn taskbar_custom_text_color_validated() {
        let mut s: Settings = serde_json::from_str(
            r##"{"taskbar_glass_text":"custom","taskbar_glass_text_custom":"#1a2B3c","taskbar_ceramic_text":"custom","taskbar_ceramic_text_custom":"#ZZZZZZ"}"##,
        )
        .unwrap();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_glass_text, "custom");
        assert_eq!(s.taskbar_glass_text_custom, "#1a2B3c");
        // 非法自定义色 + custom 预设 → 回落 orig，自定义色清空。
        assert_eq!(s.taskbar_ceramic_text, "orig");
        assert_eq!(s.taskbar_ceramic_text_custom, "");

        let mut s = Settings::default();
        s.taskbar_glass_text = "custom".into();
        s.taskbar_glass_text_custom = "rgb(1,2,3)".into();
        s.normalize_taskbar();
        assert_eq!(s.taskbar_glass_text, "orig");
        assert_eq!(s.taskbar_glass_text_custom, "");
    }

    #[test]
    fn source_orders_keep_custom_order_and_drop_invalid() {
        let mut s: Settings = serde_json::from_str(
            r#"{"lyrics_sources":["lrclib","netease"],"lyrics_source_order":["lrclib","unknown","netease","lrclib"],"recognize_order":["qq","netease"],"qq_recognize_enabled":true,"netease_recognize_enabled":true}"#,
        )
        .unwrap();
        s.normalize_sources();
        assert_eq!(s.lyrics_source_order, vec!["lrclib", "netease", "qq"]);
        assert_eq!(s.lyrics_sources, vec!["lrclib", "netease"]);
        assert_eq!(
            s.recognize_order,
            vec!["qq", "netease", "shazam", "acrcloud", "audd"]
        );
        assert_eq!(s.enabled_recognizers(), vec!["qq", "netease", "shazam"]);
    }

    #[test]
    fn enabled_recognizers_respect_switches_keys_and_order() {
        let mut s = Settings::default();
        s.recognize_order = vec![
            "audd".into(),
            "acrcloud".into(),
            "qq".into(),
            "shazam".into(),
            "netease".into(),
        ];
        s.audd_token = "token".into();
        s.acr_access_key = "key".into();
        s.acr_access_secret = "secret".into();
        s.qq_recognize_enabled = false;
        s.netease_recognize_enabled = false;
        assert_eq!(s.enabled_recognizers(), vec!["audd", "acrcloud", "shazam"]);

        s.audd_recognize_enabled = false;
        s.acr_access_secret.clear();
        assert_eq!(s.enabled_recognizers(), vec!["shazam"]);
    }

    #[test]
    fn font_family_keeps_only_three_choices() {
        assert_eq!(normalize_font_family(""), "");
        assert_eq!(normalize_font_family("Microsoft YaHei UI"), "");
        assert_eq!(normalize_font_family("Noto Sans SC"), "Noto Sans SC");
        assert_eq!(normalize_font_family("LXGW WenKai GB Lite"), "LXGW WenKai GB Lite");
        assert_eq!(normalize_font_family("LXGW WenKai GB Lite Light"), "LXGW WenKai GB Lite");
        assert_eq!(normalize_font_family("Sarasa UI SC"), "");
        assert_eq!(normalize_font_family("Glow Sans SC"), "");
    }
}