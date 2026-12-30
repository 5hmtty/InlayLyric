//! LRC 解析与按时间定位歌词行。

use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;

fn tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]").unwrap())
}

fn offset_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\[offset:\s*([+-]?\d+)\s*\]").unwrap())
}

fn meta_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\s*(作词|作曲|词|曲|编曲|制作人|监制|出品人|出品|发行|录音|录音师|混音|母带|合声|和声|合声编写|和声编写|吉他|贝斯|鼓|键盘|弦乐|钢琴|OP|SP|统筹|企划|策划|演唱|原唱|宣发|文案|封面|视觉|MV导演|导演)\s*[:：]",
        )
        .unwrap()
    })
}

/// 一行歌词。
#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub time_ms: i64,
    pub text: String,
    pub trans: String,
    pub roman: String,
}

fn is_meta_line(text: &str, time_ms: i64, order: usize) -> bool {
    if meta_re().is_match(text) {
        return true;
    }
    order < 6 && time_ms <= 5_000 && text.contains(" - ") && text.chars().count() < 40
}

/// 把 LRC 文本拆成 (时间 ms, 文本) 列表。
fn tagged_entries(text: &str) -> Vec<(i64, String)> {
    if text.is_empty() {
        return Vec::new();
    }
    let shift: i64 = offset_re()
        .captures(text)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .unwrap_or(0);

    let mut out = Vec::new();
    for raw in text.lines() {
        let tags: Vec<_> = tag_re().captures_iter(raw).collect();
        if tags.is_empty() {
            continue;
        }
        let content = tag_re().replace_all(raw, "").trim().to_string();
        if content.is_empty() || content.starts_with("//") {
            continue;
        }
        for tag in tags {
            let mm: i64 = tag.get(1).unwrap().as_str().parse().unwrap_or(0);
            let ss: i64 = tag.get(2).unwrap().as_str().parse().unwrap_or(0);
            let frac = tag.get(3).map(|m| m.as_str()).unwrap_or("0");
            let ms: i64 = if frac.len() >= 2 {
                let padded = format!("{frac:0<3}");
                padded[..3].parse().unwrap_or(0)
            } else {
                frac.parse::<i64>().unwrap_or(0) * 100
            };
            let t = (mm * 60_000 + ss * 1_000 + ms - shift).max(0);
            out.push((t, content.clone()));
        }
    }
    out
}

fn attach(lines: &mut [Line], entries: &[(i64, String)], is_trans: bool) {
    if entries.is_empty() || lines.is_empty() {
        return;
    }
    for line in lines.iter_mut() {
        let mut best_txt = String::new();
        let mut best_d = 181i64;
        for (t, txt) in entries {
            let d = (t - line.time_ms).abs();
            if d < best_d {
                best_d = d;
                best_txt = txt.clone();
            }
        }
        if !best_txt.is_empty() {
            if is_trans {
                line.trans = best_txt;
            } else {
                line.roman = best_txt;
            }
        }
    }
}

/// 解析 LRC，附带翻译与罗马音。
pub fn parse(text: &str, trans_text: &str, roman_text: &str) -> Vec<Line> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<Line> = tagged_entries(text)
        .into_iter()
        .map(|(t, content)| Line { time_ms: t, text: content, trans: String::new(), roman: String::new() })
        .collect();
    lines.sort_by_key(|l| l.time_ms);

    let mut dedup: Vec<Line> = Vec::new();
    for line in lines {
        if let Some(last) = dedup.last() {
            if (line.time_ms - last.time_ms).abs() < 1 && line.text == last.text {
                continue;
            }
        }
        dedup.push(line);
    }

    let mut kept = Vec::new();
    for (order, line) in dedup.into_iter().enumerate() {
        if is_meta_line(&line.text, line.time_ms, order) {
            continue;
        }
        kept.push(line);
    }
    // “纯音乐，请欣赏”这类单行提示按无歌词处理，交给界面回退展示标题与作者。
    if kept.len() == 1 && kept[0].text.contains("纯音乐") {
        return Vec::new();
    }

    let trans_entries = tagged_entries(trans_text);
    let roman_entries = tagged_entries(roman_text);
    attach(&mut kept, &trans_entries, true);
    attach(&mut kept, &roman_entries, false);
    kept
}

/// 返回 pos_ms 时刻对应的行下标；在第一行之前返回 -1。
pub fn index_at(lines: &[Line], pos_ms: i64) -> i32 {
    if lines.is_empty() {
        return -1;
    }
    let idx = lines.partition_point(|l| l.time_ms <= pos_ms);
    idx as i32 - 1
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_attaches_translation_and_roman() {
        let lrc_text = "[00:10.00]もう そんなんじゃ ほら\n[00:13.50]心は進化するよ\n";
        let trans = "[by:someone]\n[00:10.00]那样 已经不行 你看\n[00:13.50]不然这颗心会进化哦\n";
        let roman = "[00:10.000]mo u so n na n ja ho ra\n[00:13.620]ko ko ro wa shi n ka su ru yo\n";
        let lines = parse(lrc_text, trans, roman);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].trans, "那样 已经不行 你看");
        assert_eq!(lines[1].trans, "不然这颗心会进化哦");
        assert_eq!(lines[0].roman, "mo u so n na n ja ho ra");
        assert_eq!(lines[1].roman, "ko ko ro wa shi n ka su ru yo");
    }

    #[test]
    fn missing_extras_are_empty() {
        let lines = parse("[00:10.00]晴天\n[00:14.00]故事的小黄花\n", "", "");
        assert_eq!(lines[0].trans, "");
        assert_eq!(lines[0].roman, "");
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn single_instrumental_notice_is_treated_as_no_lyrics() {
        assert!(parse("[00:00.00]纯音乐，请欣赏\n", "", "").is_empty());
        assert!(parse("[00:01.00]纯音乐 请欣赏\n", "", "").is_empty());
    }

    #[test]
    fn only_single_instrumental_line_is_dropped() {
        let lines = parse("[00:00.00]纯音乐，请欣赏\n[00:05.00]真正的歌词\n", "", "");
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn drops_credit_lines_and_indexes() {
        let text = "[00:00.00]作词：某某\n[00:02.00]第一句\n[00:05.50]第二句\n";
        let lines = parse(text, "", "");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "第一句");
        assert_eq!(index_at(&lines, 1_000), -1);
        assert_eq!(index_at(&lines, 2_000), 0);
        assert_eq!(index_at(&lines, 6_000), 1);
    }
}