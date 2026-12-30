//! 桌面壳：Tauri 应用入口、命令与托盘。

pub mod autostart;
pub mod commands;
pub mod cover_color;
pub mod desk;
pub mod hotkey;
pub mod state;
pub mod taskbar;
pub mod tray;

use state::{AppState, RecognizeOutcome};
use tauri::{AppHandle, Emitter, Manager};
use std::io::Write;
use std::time::{Duration, Instant};

use crate::recognize::Match;
use desk::ActiveLyric;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) fn log_line(message: impl AsRef<str>) {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let line = format!("[{ms}] {}", message.as_ref());
    eprintln!("{line}");
    let path = crate::settings::data_dir().join("recognize.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::metadata(&path).map(|m| m.len() >= MAX_LOG_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{line}");
    }
}

const RETRY_WAITS: [u64; 3] = [3, 6, 12];
const VERIFY_DELAY_SECONDS: u64 = 3;

/// 切到外部播放器模式时通知前端复位识别状态，并立即拉取一次外部播放器媒体状态。
pub(crate) fn on_lyric_source_updated(app: &AppHandle, source: &str) {
    if source != "media" {
        return;
    }
    log_line("recognize stopped reason=lyric_source_media");
    let _ = app.emit("recognize-state", "idle");
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let playback = handle.state::<AppState>().poll_media().await;
        let _ = handle.emit("media-state", playback);
        desk::emit(&handle);
    });
}

fn ensure_capture_fresh(app: &AppHandle, context: &str) {
    let state = app.state::<AppState>();
    let Some(reason) = state.capture_stale_reason() else { return };
    let device = state.settings_snapshot().device;
    match state.start_capture(&device) {
        Ok(()) => {
            log_line(format!(
                "capture refresh context={context} reason={reason} device={device:?}"
            ));
            // 等环形缓冲积累到识别所需的最短长度，避免刷新后第一次送检必然失败。
            for _ in 0..36 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if let Ok((pcm, rate)) = state.recent_audio(2.0) {
                    if rate > 0 && pcm.len() as f32 / rate as f32 >= 1.6 {
                        break;
                    }
                }
            }
        }
        Err(e) => log_line(format!(
            "capture refresh failed context={context} reason={reason} error={e}"
        )),
    }
}

fn track_identity(title: &str, artist: &str) -> String {
    format!("{}\u{1}{}", title.trim(), artist.trim())
}

/// 切歌结果与当前曲目不同时，延迟几秒复核一次；防止短采样把串烧/错误指纹当成换曲。
fn schedule_verify_if_changed(
    app: &AppHandle,
    previous: Option<&ActiveLyric>,
    outcome: &RecognizeOutcome,
    since_mark: Option<u64>,
) {
    let Some(matched) = outcome.matched.as_ref() else { return };
    let Some(prev) = previous else { return };
    if same_track(prev, matched) {
        return;
    }
    let token = app.state::<AppState>().recognize_token();
    let expected = track_identity(&matched.title, &matched.artist);
    let prev_label = format!("{} - {}", prev.title, prev.artist);
    let next_label = format!("{} - {}", matched.title, matched.artist);
    // 网易云在串烧、混音、翻唱片段上可能持续给出错误曲目，复核时把它排到其他源之后，
    // 让 Shazam / QQ 先提供第二意见；其他源都未命中时仍会回退到网易云。
    let demote_provider = (matched.provider == "netease").then(|| "netease".to_string());
    log_line(format!(
        "verify scheduled reason=changed from={prev_label} to={next_label} provider={} sample={:.1}s delay={VERIFY_DELAY_SECONDS}s",
        matched.provider, outcome.sample_seconds
    ));
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(VERIFY_DELAY_SECONDS));
        {
            let state = handle.state::<AppState>();
            if state.settings_snapshot().lyric_source == "media" {
                log_line("verify cancelled reason=lyric_source_media");
                return;
            }
            let current_token = state.recognize_token();
            if current_token != token {
                log_line(format!(
                    "verify cancelled reason=token_changed token={token}/{current_token}"
                ));
                return;
            }
            let identity = state
                .recognized_track()
                .map(|(title, artist, _)| track_identity(&title, &artist));
            if identity.as_deref() != Some(expected.as_str()) {
                log_line(format!(
                    "verify cancelled reason=track_changed expected={next_label}"
                ));
                return;
            }
        }
        log_line(format!("verify trigger expected={next_label}"));
        let outcome = tauri::async_runtime::block_on(recognize_once_verify(
            &handle,
            since_mark,
            demote_provider.as_deref(),
        ));
        log_line(format!(
            "verify outcome matched={} message={:?}",
            outcome
                .matched
                .as_ref()
                .map(|m| format!("{} - {} ({})", m.title, m.artist, m.provider))
                .unwrap_or_default(),
            outcome.message
        ));
    });
}

/// 复核一次识别结果：同一首歌也接受新的偏移并重新对齐歌词；无 offset 的同曲结果不覆盖旧位置。
async fn perform_recognize(
    app: &AppHandle,
    since_mark: Option<u64>,
    seconds_override: Option<f32>,
    previous: Option<&ActiveLyric>,
    verify_only: bool,
    demote_provider: Option<&str>,
) -> RecognizeOutcome {
    let state = app.state::<AppState>();
    let outcome = state
        .recognize_with_priority(seconds_override, since_mark, demote_provider)
        .await;
    let same = previous.is_some_and(|prev| {
        outcome
            .matched
            .as_ref()
            .is_some_and(|matched| same_track(prev, matched))
    });
    let has_offset = outcome
        .matched
        .as_ref()
        .and_then(|matched| matched.play_offset_ms)
        .is_some();
    // 复核时同曲但拿不到偏移（例如 Shazam 未返回 offset）不能把已对齐的时钟退回 0。
    if verify_only && same && !has_offset {
        if let Some(prev) = previous {
            state.restore_recognized(Some(prev.clone()));
        }
    }
    let matched = outcome.matched.is_some();
    let publish = if verify_only {
        matched && (!same || has_offset)
    } else {
        true
    };
    if publish {
        state.set_last_outcome(outcome.clone());
        desk::emit(app);
        let _ = app.emit("recognize-done", &outcome);
        let _ = app.emit(
            "recognize-state",
            if matched { "ok" } else { "fail" },
        );
    }
    log_line(format!(
        "perform_recognize verify={verify_only} matched={} message={:?} sample={:.1}s elapsed={}ms same_track={same} offset={} published={publish}",
        outcome.matched.as_ref().map(|m| format!("{} - {}", m.title, m.artist)).unwrap_or_default(),
        outcome.message,
        outcome.sample_seconds,
        outcome.elapsed_ms,
        if has_offset { "yes" } else { "no" },
    ));
    outcome
}

/// 手动触发一次识别（点击任务栏 / 快捷键 / 托盘 / 设置页按钮）。
/// 失败后按 3s → 6s → 12s 最多重试 3 次；新的识别触发会让旧重试失效。
pub async fn recognize_once(app: &AppHandle) -> RecognizeOutcome {
    recognize_once_with(app, true, false, None, None, false, None).await
}

/// 切歌检测触发时使用：只采切歌边界后的音频，受本地音乐门控与自动冷却约束。
pub async fn recognize_once_for_switch(app: &AppHandle, since_mark: Option<u64>) -> RecognizeOutcome {
    recognize_once_with(app, false, true, since_mark, None, false, None).await
}

/// 换曲后的一次复核：失败不覆盖当前结果，也不启动自动重试。
async fn recognize_once_verify(
    app: &AppHandle,
    since_mark: Option<u64>,
    demote_provider: Option<&str>,
) -> RecognizeOutcome {
    recognize_once_with(app, false, false, since_mark, Some(6.0), true, demote_provider).await
}

fn skipped_outcome(message: impl Into<String>) -> RecognizeOutcome {
    RecognizeOutcome {
        matched: None,
        lyrics: None,
        sample_seconds: 0.0,
        elapsed_ms: 0,
        message: Some(message.into()),
    }
}

async fn recognize_once_with(
    app: &AppHandle,
    manual: bool,
    force_retry: bool,
    since_mark: Option<u64>,
    sample_override: Option<f32>,
    verify_only: bool,
    demote_provider: Option<&str>,
) -> RecognizeOutcome {
    let state = app.state::<AppState>();
    if !manual && !verify_only && state.is_recognizing() {
        log_line("recognize_once skipped reason=already_recognizing");
        return skipped_outcome("正在识别中");
    }
    if !verify_only {
        if let Err(wait) = state.try_begin_trigger(manual) {
            log_line(format!(
                "recognize_once skipped reason=cooldown manual={manual} wait_ms={}",
                wait.as_millis()
            ));
            return skipped_outcome("操作太频繁，请稍候");
        }
    }
    if !manual && !verify_only {
        if let Err(reason) = state.check_music_gate() {
            log_line(format!("recognize_once skipped reason=music_gate:{reason}"));
            return skipped_outcome("未检测到明显音乐");
        }
    }
    let token = state.begin_recognize();
    state.set_recognizing(true);
    let settings = state.settings_snapshot();
    let auto = !verify_only && (settings.auto_recognize || force_retry);
    log_line(format!(
        "recognize_once start token={token} manual={manual} auto_retry={auto} verify={verify_only} since_mark={since_mark:?} sample_override={sample_override:?}"
    ));
    if !verify_only {
        let _ = app.emit("recognize-started", ());
    }
    ensure_capture_fresh(app, if verify_only { "recognize_verify" } else { "recognize_once" });
    let previous_before = state.current_recognized();
    let outcome = perform_recognize(
        app,
        since_mark,
        sample_override,
        previous_before.as_ref(),
        verify_only,
        demote_provider,
    )
    .await;
    if !verify_only {
        schedule_verify_if_changed(app, previous_before.as_ref(), &outcome, since_mark);
    }
    if outcome.matched.is_some() || !auto {
        state.set_recognizing(false);
    }
    if outcome.matched.is_none() && auto {
        let handle = app.clone();
        // 初始送检长度跟随本次触发（曲尾首次 3s 仍按 3→6→9…递增长度重试）。
        let mut sample_secs = sample_override.unwrap_or(settings.sample_seconds);
        let first_wait = RETRY_WAITS[0];
        let next_sample = (sample_secs + 3.0).min(15.0);
        log_line(format!(
            "retry scheduled token={token} attempt=1 wait={first_wait}s next_sample={next_sample:.1}s"
        ));
        let _ = app.emit(
            "recognize-retry",
            serde_json::json!({ "attempt": 1, "wait_secs": first_wait, "sample_secs": next_sample }),
        );
        std::thread::spawn(move || {
            for (idx, &wait) in RETRY_WAITS.iter().enumerate() {
                let attempt = (idx + 1) as u64;
                log_line(format!("retry thread sleeping wait={wait}s attempt={attempt}"));
                std::thread::sleep(std::time::Duration::from_secs(wait));
                let state = handle.state::<AppState>();
                let current_token = state.recognize_token();
                let snap = state.settings_snapshot();
                let auto_now = (snap.auto_recognize || force_retry) && snap.lyric_source != "media";
                log_line(format!(
                    "retry wake token={token} current_token={current_token} auto={auto_now}"
                ));
                if current_token != token || !auto_now {
                    if !auto_now && current_token == token {
                        state.set_recognizing(false);
                        let _ = handle.emit("recognize-state", "idle");
                    }
                    log_line(format!(
                        "retry stop token={token} reason={}",
                        if current_token != token { "token_changed" } else { "auto_retry_off" }
                    ));
                    break;
                }
                if let Err(reason) = state.check_music_gate() {
                    log_line(format!("retry attempt={attempt} skipped reason=music_gate:{reason}"));
                    if idx + 1 >= RETRY_WAITS.len() {
                        state.set_recognizing(false);
                        let _ = handle.emit("recognize-state", "idle");
                    }
                    continue;
                }
                sample_secs = (sample_secs + 3.0).min(15.0);
                log_line(format!(
                    "retry attempt={attempt} token={token} sample={sample_secs:.1}s"
                ));
                let _ = handle.emit("recognize-started", ());
                ensure_capture_fresh(&handle, "retry");
                let previous_before = state.current_recognized();
                let outcome = tauri::async_runtime::block_on(state.recognize(Some(sample_secs), since_mark));
                // 请求飞行期间若令牌失效或已切到外部播放器，直接丢弃过期结果。
                if state.recognize_token() != token || state.settings_snapshot().lyric_source == "media" {
                    log_line(format!("retry stale outcome discarded token={token}"));
                    break;
                }
                state.set_last_outcome(outcome.clone());
                desk::emit(&handle);
                let _ = handle.emit("recognize-done", &outcome);
                let _ = handle.emit("recognize-state", if outcome.matched.is_some() { "ok" } else { "fail" });
                schedule_verify_if_changed(&handle, previous_before.as_ref(), &outcome, since_mark);
                log_line(format!(
                    "retry outcome attempt={attempt} matched={} message={:?} sample={:.1}s elapsed={}ms",
                    outcome.matched.as_ref().map(|m| format!("{} - {}", m.title, m.artist)).unwrap_or_default(),
                    outcome.message,
                    outcome.sample_seconds,
                    outcome.elapsed_ms,
                ));
                if outcome.matched.is_some() {
                    state.set_recognizing(false);
                    log_line(format!("retry success attempt={attempt} token={token}"));
                    break;
                }
                if idx + 1 >= RETRY_WAITS.len() {
                    state.set_recognizing(false);
                    log_line(format!(
                        "retry stop token={token} reason=max_attempts attempts={attempt}"
                    ));
                    break;
                }
                let next_wait = RETRY_WAITS[idx + 1];
                let next = (sample_secs + 3.0).min(15.0);
                log_line(format!(
                    "retry scheduled token={token} attempt={} wait={next_wait}s next_sample={next:.1}s",
                    attempt + 1
                ));
                let _ = handle.emit(
                    "recognize-retry",
                    serde_json::json!({ "attempt": attempt + 1, "wait_secs": next_wait, "sample_secs": next }),
                );
            }
        });
    } else if outcome.matched.is_none() {
        log_line(format!("retry skipped token={token} auto_retry={auto}"));
    }
    outcome
}

fn now_wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 歌曲时钟到达曲尾的墙钟时刻（歌词偏移不改变曲目时长）。
fn auto_end_wall_ms(anchor_wall_ms: i64, anchor_offset_ms: i64, duration_ms: i64) -> i64 {
    anchor_wall_ms + (duration_ms - anchor_offset_ms).max(0)
}

fn normalize_track_text(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 判断一次识别结果是否仍然是上一首（含不同识曲源返回的中英文标题差异、歌尾位置兜底）。
fn same_track(prev: &ActiveLyric, matched: &Match) -> bool {
    let prev_title = normalize_track_text(&prev.title);
    let next_title = normalize_track_text(&matched.title);
    if !prev_title.is_empty() && prev_title == next_title {
        return true;
    }
    let (short, long) = if prev_title.chars().count() <= next_title.chars().count() {
        (&prev_title, &next_title)
    } else {
        (&next_title, &prev_title)
    };
    if short.chars().count() >= 3 && long.contains(short.as_str()) {
        return true;
    }
    if let (Some(duration), Some(offset)) = (prev.duration_ms, matched.play_offset_ms) {
        if offset >= 30_000 && (offset - duration).abs() <= 20_000 {
            return true;
        }
    }
    false
}

/// 播完自动识别：歌曲时钟越过曲尾 3 秒后再识别（首次只取新歌开头 3 秒），
/// 同名时按新偏移重锚并退避后再试，避免长曲尾重复触发。
fn auto_end_monitor(handle: AppHandle) {
    const END_WAIT_MS: i64 = 3_000;
    const FIRST_SAMPLE_SECONDS: f32 = 3.0;
    const SAME_WAIT_BASE_SECONDS: i64 = 4;
    const SAME_WAIT_MAX_SECONDS: i64 = 48;

    const MISS_WAITS_SECS: [i64; 3] = [10, 20, 40];

    let mut last_anchor = -1i64;
    let mut next_attempt_at = 0i64;
    let mut same_waits = 0u32;
    let mut miss_count = 0usize;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let (enabled, info) = {
            let state = handle.state::<AppState>();
            let settings = state.settings_snapshot();
            (
                settings.auto_recognize && settings.lyric_source != "media",
                state.recognized_clock(),
            )
        };
        if !enabled {
            last_anchor = -1;
            next_attempt_at = 0;
            same_waits = 0;
            miss_count = 0;
            continue;
        }
        let Some((title, artist, anchor_wall, duration, anchor_offset, playing)) = info else {
            last_anchor = -1;
            next_attempt_at = 0;
            same_waits = 0;
            miss_count = 0;
            continue;
        };
        if anchor_wall != last_anchor {
            last_anchor = anchor_wall;
            next_attempt_at = 0;
            same_waits = 0;
            miss_count = 0;
            log_line(format!(
                "auto_end armed title={title} artist={artist} anchor={anchor_wall} offset={anchor_offset} duration={duration:?}"
            ));
        }
        if miss_count >= MISS_WAITS_SECS.len() {
            continue;
        }
        let Some(duration) = duration.filter(|d| *d >= 10_000) else {
            continue;
        };
        if !playing {
            continue;
        }
        let now = now_wall_ms();
        let end_wall = auto_end_wall_ms(anchor_wall, anchor_offset, duration);
        if now < end_wall + END_WAIT_MS || now < next_attempt_at {
            continue;
        }
        if handle.state::<AppState>().is_recognizing() {
            continue;
        }
        let sample_override = if same_waits == 0 && miss_count == 0 { Some(FIRST_SAMPLE_SECONDS) } else { None };
        let before = handle.state::<AppState>().current_recognized();
        log_line(format!(
            "auto_end trigger title={title} end_wall={end_wall} now={now} after_end_ms={} same_waits={same_waits} miss_count={miss_count} sample={sample_override:?}",
            now - end_wall
        ));
        let outcome = tauri::async_runtime::block_on(recognize_once_with(
            &handle,
            false,
            false,
            None,
            sample_override,
            false,
            None,
        ));
        let now_after = now_wall_ms();
        match outcome.matched.as_ref() {
            Some(m) if before.as_ref().is_some_and(|p| same_track(p, m)) => {
                let wait = (SAME_WAIT_BASE_SECONDS * 2i64.pow(same_waits.min(4))).min(SAME_WAIT_MAX_SECONDS);
                same_waits += 1;
                miss_count = 0;
                next_attempt_at = now_after + wait * 1000;
                log_line(format!(
                    "auto_end still same track title={} matched={} - {} wait={wait}s",
                    before.as_ref().map(|p| p.title.as_str()).unwrap_or(""),
                    m.title,
                    m.artist
                ));
            }
            Some(m) => {
                same_waits = 0;
                miss_count = 0;
                next_attempt_at = 0;
                log_line(format!(
                    "auto_end done matched={} - {} message={:?}",
                    m.title, m.artist, outcome.message
                ));
            }
            None => {
                let wait = MISS_WAITS_SECS[miss_count.min(MISS_WAITS_SECS.len() - 1)];
                miss_count += 1;
                next_attempt_at = now_after + wait * 1000;
                log_line(format!(
                    "auto_end miss count={miss_count} wait={wait}s message={:?}",
                    outcome.message
                ));
            }
        }
    }
}

/// 切歌自动检测：直播中途换歌（包括主播说话隔开）时主动触发重新识别。
/// 只分析本地音频特征，不联网；检测到换歌时直接发起新识别。
fn switch_monitor(handle: AppHandle) {
    use crate::recognize::switch_detector::SwitchDetector;

    const WINDOW_SECONDS: f32 = 5.4;
    const PROBE_LOG_INTERVAL: f64 = 5.0;
    let origin = std::time::Instant::now();
    let mut detector = SwitchDetector::new();
    let mut last_identity: Option<String> = None;
    let mut last_reason = String::new();
    let mut last_probe = -PROBE_LOG_INTERVAL;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(800));
        let now = origin.elapsed().as_secs_f64();
        let (enabled, track, audio, token_now) = {
            let state = handle.state::<AppState>();
            let settings = state.settings_snapshot();
            let enabled = settings.switch_detect && settings.lyric_source != "media";
            let track = if enabled { state.recognized_track() } else { None };
            let audio = if enabled && track.is_some() {
                state.recent_audio_with_mark(WINDOW_SECONDS).ok()
            } else {
                None
            };
            (enabled, track, audio, state.recognize_token())
        };
        if !enabled {
            detector = SwitchDetector::new();
            last_identity = None;
            last_reason.clear();
            continue;
        }
        let _ = token_now;
        let current_identity = track.as_ref().map(|(t, a, _)| format!("{t}\u{1}{a}"));
        let Some((title, artist, _anchor)) = track else {
            last_identity = None;
            last_reason.clear();
            continue;
        };
        let identity = current_identity.expect("track identity");
        if last_identity.as_deref() != Some(identity.as_str()) {
            if last_identity.is_some() {
                detector.note_track_started(now);
                log_line(format!("switch new track title={title} artist={artist}"));
            } else {
                // 首次拿到识别结果：建立基线，也从前一首刚结束的位置重新开始判断。
                detector.reset();
                log_line(format!("switch track baseline title={title} artist={artist}"));
            }
            last_identity = Some(identity.clone());
            last_reason.clear();
        }
        let Some((pcm, sr, snapshot_mark)) = audio else {
            continue;
        };
        if now - last_probe >= PROBE_LOG_INTERVAL {
            last_probe = now;
            let stats = crate::recognize::switch_detector::audio_stats(&pcm, sr);
            log_line(format!(
                "switch probe rms_med={:.5} rms_p90={:.5} tonal_med={:.3} tonal_p90={:.3} active={:.2}",
                stats.rms_median, stats.rms_p90, stats.tonal_median, stats.tonal_p90, stats.active_ratio
            ));
        }
        let verdict = detector.analyze(&pcm, sr, now);
        if verdict.reason != last_reason {
            log_line(format!(
                "switch verdict reason={} mode={} sim={:.3} tonal={:.3} streak={} gap={:.2} cooldown_left={:.1}",
                verdict.reason,
                verdict.mode,
                verdict.similarity,
                verdict.tonal,
                verdict.streak,
                verdict.gap,
                detector.cooldown_left(now),
            ));
            last_reason = verdict.reason.clone();
        }
        if !verdict.trigger {
            continue;
        }
        log_line(format!(
            "switch trigger mode={} reason={} sim={:.3} tonal={:.3} gap={:.2} new_age={:.2}s title={title} artist={artist}",
            verdict.mode, verdict.reason, verdict.similarity, verdict.tonal, verdict.gap, verdict.new_age
        ));
        // 只取新歌开始之后的音频：new_age 是新歌已连续播放的时长，
        // 从分析快照末端往前回退该时长得到切歌边界，再留 0.15s 安全余量避免混入上一首尾音。
        let age = verdict.new_age.max(0.0);
        let offset_secs = (age - 0.15).max(1.5);
        let drop_samples = (offset_secs * sr as f32).round() as u64;
        let boundary_mark = snapshot_mark.saturating_sub(drop_samples);
        log_line(format!(
            "switch boundary snapshot_mark={snapshot_mark} boundary_mark={boundary_mark} new_age={age:.2}s offset={offset_secs:.2}s"
        ));
        let outcome =
            tauri::async_runtime::block_on(recognize_once_for_switch(&handle, Some(boundary_mark)));
        let now_after = origin.elapsed().as_secs_f64();
        match outcome.matched.as_ref() {
            Some(m) => {
                let same = m.title.trim() == title.trim() && m.artist.trim() == artist.trim();
                if same {
                    detector.note_false_alarm(now_after);
                    log_line(format!(
                        "switch false alarm same track title={} artist={} cooldown_left={:.1}",
                        m.title,
                        m.artist,
                        detector.cooldown_left(now_after)
                    ));
                } else {
                    detector.note_track_started(now_after);
                    let recognized_identity = format!("{}\u{1}{}", m.title, m.artist);
                    last_identity = Some(recognized_identity);
                    log_line(format!(
                        "switch recognized new track title={} artist={} cooldown_left={:.1} verify_in={}s",
                        m.title,
                        m.artist,
                        detector.cooldown_left(now_after),
                        VERIFY_DELAY_SECONDS
                    ));
                }
            }
            None => {
                log_line(format!("switch recognize failed message={:?} (retry continues)", outcome.message));
            }
        }
        last_reason.clear();
    }
}

fn audio_is_silent(pcm: &[f32], rate: u32) -> bool {
    let secs = if rate > 0 { pcm.len() as f32 / rate as f32 } else { 0.0 };
    secs < 0.6 || !pcm.iter().any(|s| s.abs() > 2e-5)
}

/// 持续静音（播放器关闭 / 视频播完）后清空已识别曲目，让桌面歌词与任务栏状态复位。
fn idle_monitor(handle: AppHandle) {
    const SILENCE_RESET: Duration = Duration::from_secs(8);
    let mut silent_since: Option<Instant> = None;
    let mut wait_after_reset = false;
    loop {
        std::thread::sleep(Duration::from_millis(400));
        let state = handle.state::<AppState>();
        if state.settings_snapshot().lyric_source == "media" {
            silent_since = None;
            wait_after_reset = false;
            continue;
        }
        if state.recognized_track().is_none() {
            silent_since = None;
            if wait_after_reset && state.settings_snapshot().auto_recognize {
                let resumed = match state.recent_audio(2.0) {
                    Ok((pcm, rate)) if !audio_is_silent(&pcm, rate) => {
                        let st = crate::recognize::switch_detector::audio_stats(&pcm, rate);
                        st.rms_p90 > 0.0002 && st.active_ratio >= 0.25
                    }
                    _ => false,
                };
                if resumed {
                    wait_after_reset = false;
                    drop(state);
                    log_line("idle wake recognize reason=audio_resumed");
                    let _ = tauri::async_runtime::block_on(recognize_once_with(
                        &handle,
                        false,
                        false,
                        None,
                        None,
                        false,
                        None,
                    ));
                }
            }
            continue;
        }
        wait_after_reset = false;
        let silent = match state.capture_stale_reason() {
            Some(_) => true,
            None => match state.recent_audio(1.2) {
                Ok((pcm, rate)) => audio_is_silent(&pcm, rate),
                Err(_) => true,
            },
        };
        if !silent {
            silent_since = None;
            continue;
        }
        let since = *silent_since.get_or_insert_with(Instant::now);
        if since.elapsed() < SILENCE_RESET {
            continue;
        }
        if state.clear_recognized() {
            log_line("state reset reason=silence after=8.0s");
            desk::emit(&handle);
            let _ = handle.emit("recognize-state", "idle");
            taskbar::refresh(&handle);
            wait_after_reset = true;
        }
        silent_since = None;
    }
}

/// 单实例互斥锁：已存在实例时唤醒原设置窗口并返回 None。
#[cfg(windows)]
fn acquire_single_instance() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\InlayLyricSingleInstance")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(hwnd) = FindWindowW(None, w!("InlayLyric")) {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            return None;
        }
        Some(handle)
    }
}

/// 启动桌面应用。
pub fn run() {
    #[cfg(windows)]
    let _single_instance = match acquire_single_instance() {
        Some(h) => h,
        None => return,
    };
    let state = AppState::new();
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            commands::list_devices,
            commands::get_settings,
            commands::save_settings,
            commands::get_status,
            commands::recognize_now,
            commands::get_last_outcome,
            commands::retry_capture,
            commands::get_desk_state,
            commands::media_sessions,
            commands::media_now_playing,
            commands::media_lyrics,
            commands::media_state,
            commands::toggle_playback,
            commands::patch_desk_settings,
            commands::desk_resize,
            commands::save_desk_position,
            commands::reset_desk_position,
            commands::desk_start_drag,
            commands::taskbar_menu,
            commands::taskbar_menu_action,
            commands::taskbar_menu_close,
            commands::taskbar_menu_resize,
            commands::taskbar_menu_flyout,
            commands::show_settings_window,
            commands::open_github,
            commands::open_url,
            commands::check_update,
            commands::get_app_version,
        ])
        .on_menu_event(|app, event| {
            tray::handle_app_menu(app, event.id().as_ref());
        })
        .setup(|app| {
            tray::setup(app)?;
            desk::apply_window(app.handle());
            taskbar::apply_window(app.handle());
            taskbar::setup_menu_events(app.handle());
            hotkey::start(app.handle());
            let auto_end_handle = app.handle().clone();
            std::thread::spawn(move || auto_end_monitor(auto_end_handle));
            let switch_handle = app.handle().clone();
            std::thread::spawn(move || switch_monitor(switch_handle));
            let idle_handle = app.handle().clone();
            std::thread::spawn(move || idle_monitor(idle_handle));
            let follow = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_millis(40));
                taskbar::refresh(&follow);
            });
            let media_handle = app.handle().clone();
            std::thread::spawn(move || {
                let mut last_sig: Option<String> = None;
                let mut last_playback: Option<crate::media::MediaPlayback> = None;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(700));
                    let playback = {
                        let state = media_handle.state::<AppState>();
                        tauri::async_runtime::block_on(state.poll_media())
                    };
                    let sig = playback.as_ref().map(|p| p.signature());
                    let seeked = match (&playback, &last_playback) {
                        (Some(cur), Some(prev)) => {
                            let elapsed = if prev.now_playing.playing {
                                (cur.anchor_wall_ms - prev.anchor_wall_ms).max(0)
                            } else {
                                0
                            };
                            let expected = prev.now_playing.position_ms + elapsed;
                            (cur.now_playing.position_ms - expected).abs() > 1500
                        }
                        _ => false,
                    };
                    let changed = sig != last_sig || seeked;
                    last_sig = sig;
                    last_playback = playback.clone();
                    if changed {
                        let _ = media_handle.emit("media-state", playback);
                        desk::emit(&media_handle);
                    }
                }
            });
            if std::env::args().any(|a| a == "--show") {
                tray::show_window(app.handle());
            }
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let mut attempt = 0u32;
                let mut first_fatal = true;
                let mut last_log: Option<Instant> = None;
                loop {
                    let state = handle.state::<AppState>();
                    let snap = state.settings_snapshot();
                    if snap.lyric_source == "media" {
                        attempt = 0;
                        first_fatal = true;
                        drop(state);
                        std::thread::sleep(Duration::from_millis(1200));
                        continue;
                    }
                    let reason = state.capture_stale_reason();
                    let tracking = state.recognized_track().is_some();
                    let device = snap.device;
                    let needs_refresh = match reason {
                        Some("error") | Some("not_started") => true,
                        Some(_) => tracking,
                        None => false,
                    };
                    if !needs_refresh {
                        attempt = 0;
                        first_fatal = true;
                        drop(state);
                        std::thread::sleep(Duration::from_millis(1200));
                        continue;
                    }
                    let reason = reason.unwrap_or("unknown");
                    let fatal = matches!(reason, "error" | "not_started");
                    if fatal && !first_fatal {
                        attempt = attempt.saturating_add(1);
                        drop(state);
                        std::thread::sleep(Duration::from_secs(attempt.min(5) as u64));
                    } else {
                        if fatal {
                            first_fatal = false;
                        }
                        drop(state);
                    }
                    let should_log = reason != "silence"
                        || last_log.map_or(true, |t| t.elapsed() >= Duration::from_secs(30));
                    match handle.state::<AppState>().start_capture(&device) {
                        Ok(()) => {
                            attempt = 0;
                            first_fatal = true;
                            if should_log {
                                last_log = Some(Instant::now());
                                log_line(format!(
                                    "capture refresh reason={reason} device={device:?}"
                                ));
                            }
                        }
                        Err(e) => {
                            if should_log {
                                last_log = Some(Instant::now());
                                log_line(format!(
                                    "capture refresh failed reason={reason} error={e}"
                                ));
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(1200));
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running InlayLyric");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(title: &str, artist: &str, duration_ms: Option<i64>) -> ActiveLyric {
        ActiveLyric {
            title: title.into(),
            artist: artist.into(),
            album: None,
            cover_url: None,
            cover_color: None,
            duration_ms,
            lines: Vec::new(),
            anchor_offset_ms: 160_000,
            anchor_wall_ms: 1_000_000,
            playing: true,
            source: "recognize".into(),
            has_trans: false,
            has_roman: false,
        }
    }

    fn matched(title: &str, artist: &str, offset_ms: Option<i64>) -> Match {
        Match {
            provider: "shazam".into(),
            track_id: "x".into(),
            title: title.into(),
            artist: artist.into(),
            album: None,
            cover_url: None,
            duration_ms: None,
            play_offset_ms: offset_ms,
            score: None,
        }
    }

    #[test]
    fn audio_silence_detects_closed_playback() {
        let rate = 48_000u32;
        let zeros = vec![0.0f32; rate as usize];
        assert!(audio_is_silent(&zeros, rate));
        let mut quiet = vec![0.0f32; rate as usize];
        quiet[100] = 0.0008;
        assert!(!audio_is_silent(&quiet, rate));
        assert!(audio_is_silent(&zeros[..1000], rate));
    }

    #[test]
    fn auto_end_fires_three_seconds_after_song_end() {
        let end = auto_end_wall_ms(1_000_000, 160_000, 240_000);
        assert_eq!(end, 1_080_000);
        // 曲尾刚好 0ms 时还不触发，越过 3 秒才触发（此时采样已是新歌开头）。
        assert!(end + 1_000 < end + 3_000);
    }

    #[test]
    fn same_track_handles_feat_suffix_and_punctuation() {
        let prev = active("DADDY! DADDY! DO!", "鈴木雅之", Some(254_640));
        let next = matched("Daddy ! Daddy ! Do ! (feat. Airi Suzuki)", "Masayuki Suzuki", Some(254_195));
        assert!(same_track(&prev, &next));
    }

    #[test]
    fn same_track_detects_translated_titles_at_song_end() {
        let prev = active("リセット", "向井太一", Some(249_845));
        let next = matched("Reset", "Taichi Mukai", Some(249_932));
        assert!(same_track(&prev, &next));
    }

    #[test]
    fn next_song_at_intro_is_not_old_track() {
        let prev = active("不该用情 (Dj女声版)", "莫叫姐姐", Some(250_000));
        let next = matched("中文慢摇串烧(Remix)", "呱呱", Some(319_900));
        assert!(!same_track(&prev, &next));
    }
}