//! 应用运行时状态与核心行为。

use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use reqwest::Client;

use crate::capture::devices::OutputDevice;
use crate::capture::loopback::LoopbackCapture;
use crate::capture::ring::RingBuffer;
use crate::capture::resample;
use crate::capture::session::CaptureSession;
use crate::lyrics::LyricsService;
use crate::media::{MediaPlayback, MediaService, NowPlaying};
use crate::recognize::rate_limit::{is_hard_rate_limit, RateLimiter};
use crate::recognize::{acrcloud, audd, netease, qq, shazam, Match};
use crate::settings::{self, Settings};

use super::cover_color;
use super::desk::ActiveLyric;

/// 界面展示的运行状态。
#[derive(Debug, Clone, Serialize)]
pub struct StatusInfo {
    pub capturing: bool,
    pub device_label: Option<String>,
    pub sample_rate: Option<u32>,
    pub error: Option<String>,
    pub cache_tracks: i64,
    pub cache_lyrics: i64,
}

/// 一次手动识别的结果。
#[derive(Debug, Clone, Serialize)]
pub struct RecognizeOutcome {
    pub matched: Option<Match>,
    pub lyrics: Option<crate::lyrics::LyricResult>,
    pub sample_seconds: f32,
    pub elapsed_ms: u64,
    pub message: Option<String>,
}

/// 应用状态。
pub struct AppState {
    settings: Mutex<Settings>,
    settings_op: Mutex<()>,
    capture_op: Mutex<()>,
    ring: Mutex<Option<Arc<Mutex<RingBuffer>>>>,
    session: Mutex<Option<CaptureSession>>,
    lyrics: LyricsService,
    media: MediaService,
    client: Client,
    capture_error: Mutex<Option<String>>,
    current_lyric: Mutex<Option<ActiveLyric>>,
    last_outcome: Mutex<Option<RecognizeOutcome>>,
    cover_cache: Mutex<HashMap<String, Option<[u8; 3]>>>,
    rate_limiter: Mutex<RateLimiter>,
    recognize_token: AtomicU64,
    recognizing: AtomicBool,
}

impl AppState {
    /// 载入设置并启动采集。
    pub fn new() -> Self {
        let settings = settings::load();
        let lyrics = LyricsService::open_default().unwrap_or_else(|e| {
            eprintln!("lyrics cache init failed: {e:#}");
            LyricsService::open(&std::env::temp_dir().join("inlaylyric_cache.db"))
                .expect("open temp lyrics cache")
        });
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("build http client");
        Self {
            settings: Mutex::new(settings.clone()),
            settings_op: Mutex::new(()),
            capture_op: Mutex::new(()),
            ring: Mutex::new(None),
            session: Mutex::new(None),
            lyrics,
            media: MediaService::new(),
            client,
            capture_error: Mutex::new(None),
            current_lyric: Mutex::new(None),
            last_outcome: Mutex::new(None),
            cover_cache: Mutex::new(HashMap::new()),
            rate_limiter: Mutex::new(RateLimiter::new()),
            recognize_token: AtomicU64::new(0),
            recognizing: AtomicBool::new(false),
        }
    }

    /// 开始一次新的识别流程，并让此前排队的失败重试失效。
    pub fn begin_recognize(&self) -> u64 {
        self.recognize_token.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// 取消进行中的识别与重试，并清空当前已识别曲目（切到外部播放器时调用）。
    pub fn cancel_recognize(&self) {
        self.begin_recognize();
        self.set_recognizing(false);
        self.clear_recognized();
    }

    /// 当前识别流程的令牌，用于判断失败重试是否已被新的触发取代。
    pub fn recognize_token(&self) -> u64 {
        self.recognize_token.load(Ordering::SeqCst)
    }

    pub fn set_recognizing(&self, on: bool) {
        self.recognizing.store(on, Ordering::SeqCst);
    }

    pub fn is_recognizing(&self) -> bool {
        self.recognizing.load(Ordering::SeqCst)
    }

    /// 检查触发冷却（手动 1.5s / 自动 4s）。
    pub fn try_begin_trigger(&self, manual: bool) -> Result<(), std::time::Duration> {
        let mut rl = self.rate_limiter.lock().unwrap_or_else(|p| p.into_inner());
        rl.try_trigger(manual, Instant::now())
    }

    /// 自动识别本地门控：用最近 2s 音频特征过滤静音与纯说话，避免无效发网请求。
    pub fn check_music_gate(&self) -> Result<(), &'static str> {
        let Ok((pcm, rate)) = self.recent_audio(2.0) else {
            return Ok(());
        };
        if rate == 0 || pcm.len() < (rate as usize / 2) {
            return Ok(());
        }
        let st = crate::recognize::switch_detector::audio_stats(&pcm, rate);
        if st.rms_p90 < 0.00015 {
            return Err("too_quiet");
        }
        if st.tonal_p90 < 0.16 && st.active_ratio < 0.25 {
            return Err("not_music");
        }
        Ok(())
    }

    /// 最近一次听歌识别的时钟信息，用于播完自动识别。
    pub fn recognized_clock(&self) -> Option<(String, String, i64, Option<i64>, i64, bool)> {
        let guard = self.current_lyric.lock().ok()?;
        let active = guard.as_ref()?;
        Some((
            active.title.clone(),
            active.artist.clone(),
            active.anchor_wall_ms,
            active.duration_ms,
            active.anchor_offset_ms,
            active.playing,
        ))
    }

    /// 当前识别曲目的完整快照，供自动识别识别到同曲时回滚状态。
    pub fn current_recognized(&self) -> Option<ActiveLyric> {
        self.current_lyric.lock().ok().and_then(|g| g.clone())
    }

    /// 恢复上一次识别曲目（丢弃“歌尾又认出同曲”的结果）。
    pub fn restore_recognized(&self, active: Option<ActiveLyric>) {
        if let Ok(mut guard) = self.current_lyric.lock() {
            *guard = active;
        }
    }

    /// 记录最近一次识别结果，供主窗在事件丢失或重开窗口后同步显示。
    pub fn set_last_outcome(&self, outcome: RecognizeOutcome) {
        if let Ok(mut guard) = self.last_outcome.lock() {
            *guard = Some(outcome);
        }
    }

    pub fn last_outcome(&self) -> Option<RecognizeOutcome> {
        self.last_outcome.lock().ok().and_then(|g| g.clone())
    }

    /// 当前识别曲目的身份与识别锚点，供切歌检测判断是否换了歌。
    pub fn recognized_track(&self) -> Option<(String, String, i64)> {
        let guard = self.current_lyric.lock().ok()?;
        let active = guard.as_ref()?;
        if active.source != "recognize" {
            return None;
        }
        Some((active.title.clone(), active.artist.clone(), active.anchor_wall_ms))
    }

    /// 采集会话是否在正常运行且无错误。
    pub fn capture_healthy(&self) -> bool {
        match self.session.lock() {
            Ok(guard) => match guard.as_ref() {
                Some(session) => session.is_running() && session.status().error.is_none(),
                None => false,
            },
            Err(_) => false,
        }
    }

    /// 采集流需要重建的原因：线程报错、长时间收不到数据包，或正在跟踪歌曲却持续静音。
    pub fn capture_stale_reason(&self) -> Option<&'static str> {
        let tracking = self.current_recognized().is_some();
        let guard = match self.session.lock() {
            Ok(g) => g,
            Err(_) => return Some("error"),
        };
        let Some(session) = guard.as_ref() else {
            return Some("not_started");
        };
        if !session.is_running() || session.status().error.is_some() {
            return Some("error");
        }
        if session.packet_idle() >= std::time::Duration::from_secs(2) {
            return Some("no_packets");
        }
        if tracking && session.audible_idle() >= std::time::Duration::from_secs(5) {
            return Some("silence");
        }
        None
    }

    /// 清空当前听歌识别状态（停止播放后复位歌词与桌面/任务栏展示）。
    pub fn clear_recognized(&self) -> bool {
        let had = match self.current_lyric.lock() {
            Ok(mut guard) => guard.take().is_some(),
            Err(_) => false,
        };
        if had {
            self.begin_recognize();
            self.set_recognizing(false);
        }
        had
    }

    pub fn settings_snapshot(&self) -> Settings {
        self.settings.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn active_lyric(&self) -> Option<ActiveLyric> {
        let recognized = self.current_lyric.lock().ok().and_then(|g| g.clone());
        let media = self.media_state().map(|p| ActiveLyric::from_media(&p));
        let settings = self.settings_snapshot();
        super::desk::choose_active(recognized, media, &settings.lyric_source)
    }

    /// 当前外部播放器的媒体会话，供后续歌词界面接入。
    pub fn media_now_playing(&self) -> Option<NowPlaying> {
        self.media.snapshot()
    }

    pub fn media_sessions(&self) -> Vec<NowPlaying> {
        self.media.sessions()
    }

    /// 轮询外部播放器并更新歌词缓存。
    pub async fn poll_media(&self) -> Option<MediaPlayback> {
        let settings = self.settings_snapshot();
        let mut playback = self.media.poll(&self.lyrics, &self.client, &settings).await?;
        if let Some(url) = playback
            .lyrics
            .as_ref()
            .and_then(|l| l.cover_url.clone())
            .or_else(|| playback.thumbnail_url.clone())
        {
            let color = cover_color::fetch_accent(&self.client, Some(&url), &self.cover_cache).await;
            playback.cover_color = color;
            self.media.set_cover_color(&url, color);
        }
        Some(playback)
    }

    pub fn media_state(&self) -> Option<MediaPlayback> {
        self.media.current()
    }

    /// 为当前外部播放器曲目获取歌词；缓存与多源顺序复用现有歌词服务。
    pub async fn media_lyrics(&self) -> Option<crate::lyrics::LyricResult> {
        self.poll_media().await.and_then(|p| p.lyrics)
    }

    /// 列出输出设备。
    pub fn list_devices(&self) -> Vec<OutputDevice> {
        crate::capture::devices::list_output_devices()
    }

    pub fn status(&self) -> StatusInfo {
        let (capturing, label, rate, mut error) = match self.session.lock() {
            Ok(guard) => match guard.as_ref() {
                Some(s) => {
                    let st = s.status();
                    let err = st.error.or(if st.device_lost { Some("音频设备已失效，请重新选择设备".into()) } else { None });
                    (s.is_running(), s.device_label(), s.sample_rate(), err)
                }
                None => (false, None, None, None),
            },
            Err(_) => (false, None, None, None),
        };
        if error.is_none() {
            error = self.capture_error.lock().ok().and_then(|g| g.clone());
        }
        let (cache_tracks, cache_lyrics) = self.lyrics.stats();
        StatusInfo { capturing, device_label: label, sample_rate: rate, error, cache_tracks, cache_lyrics }
    }

    /// 重新打开采集会话；device 为空表示跟随系统默认输出。
    pub fn start_capture(&self, device: &str) -> Result<(), String> {
        let _op = self.capture_op.lock().unwrap_or_else(|p| p.into_inner());
        self.stop_capture_inner();
        let dev = if device.trim().is_empty() { None } else { Some(device.trim()) };
        match Self::open_capture(dev) {
            Ok((shared, session)) => {
                if let Ok(mut ring) = self.ring.lock() {
                    ring.replace(shared);
                }
                if let Ok(mut guard) = self.session.lock() {
                    *guard = Some(session);
                }
                if let Ok(mut err) = self.capture_error.lock() {
                    *err = None;
                }
                Ok(())
            }
            Err(e) => {
                if let Ok(mut err) = self.capture_error.lock() {
                    *err = Some(e.clone());
                }
                Err(e)
            }
        }
    }

    fn open_capture(dev: Option<&str>) -> Result<(Arc<Mutex<RingBuffer>>, CaptureSession), String> {
        std::thread::scope(|scope| {
            scope
                .spawn(|| -> Result<(Arc<Mutex<RingBuffer>>, CaptureSession), String> {
                    let probe = LoopbackCapture::open(dev).map_err(|e| format!("打开设备失败: {e:#}"))?;
                    let rate = probe.sample_rate();
                    drop(probe);
                    let shared = Arc::new(Mutex::new(RingBuffer::new(rate, 18.0)));
                    let session = CaptureSession::start(dev, shared.clone()).map_err(|e| format!("启动采集失败: {e:#}"))?;
                    Ok((shared, session))
                })
                .join()
                .map_err(|_| "采集初始化线程异常".to_string())?
        })
    }

    pub fn stop_capture(&self) {
        let _op = self.capture_op.lock().unwrap_or_else(|p| p.into_inner());
        self.stop_capture_inner();
    }

    fn stop_capture_inner(&self) {
        if let Ok(mut guard) = self.session.lock() {
            if let Some(mut s) = guard.take() {
                s.stop();
            }
        }
        if let Ok(mut ring) = self.ring.lock() {
            ring.take();
        }
    }

    fn ring_snapshot_from(&self, mark: Option<u64>, seconds: f32) -> Result<(Vec<f32>, u32, u64), String> {
        let shared = self
            .ring
            .lock()
            .map_err(|_| "ring lock poisoned".to_string())?
            .clone()
            .ok_or_else(|| "尚未开始采集".to_string())?;
        let buf = shared.lock().map_err(|_| "buffer lock poisoned".to_string())?;
        let rate = buf.sample_rate();
        let pcm = match mark {
            Some(boundary) => buf.since_mark(boundary, seconds),
            None => buf.recent_seconds(seconds),
        };
        Ok((pcm, rate, buf.mark()))
    }

    /// 取最近若干秒系统音频（设备采样率），供切歌检测做本地特征分析。
    pub fn recent_audio(&self, seconds: f32) -> Result<(Vec<f32>, u32), String> {
        let (pcm, rate, _mark) = self.recent_audio_with_mark(seconds)?;
        Ok((pcm, rate))
    }

    /// 取最近音频并附带采样结束位置标记，用于计算切歌后的采样边界。
    pub fn recent_audio_with_mark(&self, seconds: f32) -> Result<(Vec<f32>, u32, u64), String> {
        self.ring_snapshot_from(None, seconds)
    }

    /// 保存设置并应用变更（自启、切换设备）。
    pub fn save_settings(&self, new_settings: Settings) -> Result<Settings, String> {
        let _op = self.settings_op.lock().unwrap_or_else(|p| p.into_inner());
        self.save_settings_inner(new_settings)
    }

    fn save_settings_inner(&self, mut new_settings: Settings) -> Result<Settings, String> {
        normalize_settings(&mut new_settings);
        let old = self.settings_snapshot();
        settings::save(&new_settings).map_err(|e| format!("保存设置失败: {e:#}"))?;
        if old.autostart != new_settings.autostart {
            if let Err(e) = crate::desktop::autostart::apply(new_settings.autostart) {
                eprintln!("autostart apply failed: {e:#}");
            }
        }
        let device_changed = old.device != new_settings.device;
        let to_media = new_settings.lyric_source == "media";
        let from_media = old.lyric_source == "media" && !to_media;
        if let Ok(mut guard) = self.settings.lock() {
            *guard = new_settings.clone();
        }
        if to_media {
            self.cancel_recognize();
            self.stop_capture();
        } else if device_changed || from_media {
            let _ = self.start_capture(&new_settings.device);
        }
        Ok(new_settings)
    }

    /// 把局部字段合并到设置并保存。
    pub fn patch_settings(&self, patch: &serde_json::Value) -> Result<Settings, String> {
        let _op = self.settings_op.lock().unwrap_or_else(|p| p.into_inner());
        let mut value = serde_json::to_value(self.settings_snapshot()).map_err(|e| e.to_string())?;
        merge_json(&mut value, patch);
        let next: Settings = serde_json::from_value(value).map_err(|e| format!("设置格式无效: {e}"))?;
        self.save_settings_inner(next)
    }

    /// 保存桌面歌词窗口逻辑坐标。
    pub fn set_desk_position(&self, x: i32, y: i32) -> Result<Settings, String> {
        let _op = self.settings_op.lock().unwrap_or_else(|p| p.into_inner());
        let mut next = self.settings_snapshot();
        if next.desk_x == x && next.desk_y == y {
            return Ok(next);
        }
        next.desk_x = x;
        next.desk_y = y;
        settings::save(&next).map_err(|e| format!("保存设置失败: {e:#}"))?;
        if let Ok(mut guard) = self.settings.lock() {
            *guard = next.clone();
        }
        Ok(next)
    }

    /// 按设置里的拖拽顺序依次尝试已启用的识别源，未启用、未配置、限流或熔断中的源自动跳过。
    async fn identify_with_fallback(
        &self,
        settings: &Settings,
        netease_pcm: &[f32],
        rate: u32,
        use_sec: f32,
        fallback_pcm: &[f32],
        demote_provider: Option<&str>,
    ) -> anyhow::Result<(Option<Match>, f32, bool)> {
        let mut errors = Vec::new();
        let fallback_sec = fallback_pcm.len() as f32 / rate as f32;
        let mut matched = None;
        let mut matched_sec = use_sec;
        let mut samples_16k: Option<Vec<f32>> = None;
        let mut tried_netease = false;
        let mut providers = settings.enabled_recognizers();
        if let Some(demote) = demote_provider {
            if let Some(pos) = providers.iter().position(|p| *p == demote) {
                let p = providers.remove(pos);
                providers.push(p);
            }
        }
        super::log_line(format!("recognize order={providers:?}"));

        for provider in providers {
            let skip = {
                let mut rl = self.rate_limiter.lock().unwrap_or_else(|p| p.into_inner());
                rl.try_acquire_provider(provider, settings.rate_limit_per_hour, Instant::now()).err()
            };
            if let Some(reason) = skip {
                super::log_line(format!("recognize provider={provider} skipped reason={reason}"));
                continue;
            }
            if provider == "netease" {
                tried_netease = true;
            }
            let result = match provider {
                "netease" => {
                    netease::identify(&self.client, netease_pcm, rate, use_sec).await
                }
                "shazam" => {
                    let samples = resample_16k(&mut samples_16k, fallback_pcm, rate);
                    shazam::identify_16k(&self.client, samples).await
                }
                "qq" => {
                    let samples = resample_16k(&mut samples_16k, fallback_pcm, rate);
                    qq::identify_16k(&self.client, samples).await
                }
                "acrcloud" => {
                    let samples = resample_16k(&mut samples_16k, fallback_pcm, rate);
                    acrcloud::identify(
                        &self.client,
                        samples,
                        &settings.acr_access_key,
                        &settings.acr_access_secret,
                        &settings.acr_host,
                    )
                    .await
                }
                "audd" => {
                    let samples = resample_16k(&mut samples_16k, fallback_pcm, rate);
                    audd::identify(&self.client, samples, &settings.audd_token).await
                }
                _ => continue,
            };
            match &result {
                Ok(_) => {
                    let mut rl = self.rate_limiter.lock().unwrap_or_else(|p| p.into_inner());
                    rl.record_ok(provider);
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    let hard = is_hard_rate_limit(&msg);
                    let tripped = {
                        let mut rl = self.rate_limiter.lock().unwrap_or_else(|p| p.into_inner());
                        rl.record_error(provider, hard, Instant::now())
                    };
                    if let Some(secs) = tripped {
                        super::log_line(format!(
                            "recognize provider={provider} circuit_open secs={secs} hard_limit={hard}"
                        ));
                    }
                }
            }
            if let Some(found) = collect_provider(provider, result, &mut errors) {
                if provider != "netease" {
                    matched_sec = fallback_sec;
                }
                matched = Some(found);
                break;
            }
        }

        if matched.is_none() && !errors.is_empty() {
            anyhow::bail!(errors.join("；"));
        }
        Ok((matched, matched_sec, tried_netease))
    }

    /// 取采样并走一遍识别 + 歌词获取；`since_mark` 存在时只取切歌边界后的音频。
    pub async fn recognize(&self, seconds_override: Option<f32>, since_mark: Option<u64>) -> RecognizeOutcome {
        self.recognize_with_priority(seconds_override, since_mark, None).await
    }

    /// 复核时可将首次命中的识别源临时降到末尾，让其他源先提供第二意见。
    pub async fn recognize_with_priority(
        &self,
        seconds_override: Option<f32>,
        since_mark: Option<u64>,
        demote_provider: Option<&str>,
    ) -> RecognizeOutcome {
        let started = Instant::now();
        let settings = self.settings_snapshot();
        let seconds = seconds_override.unwrap_or(settings.sample_seconds).clamp(1.0, 15.0);
        let fail = |msg: String, sample_seconds: f32| RecognizeOutcome {
            matched: None,
            lyrics: None,
            sample_seconds,
            elapsed_ms: started.elapsed().as_millis() as u64,
            message: Some(msg),
        };

        let snapshot_seconds = seconds.max(12.0);
        let (pcm, rate) = match self.ring_snapshot_from(since_mark, snapshot_seconds) {
            Ok((pcm, rate, _mark)) => (pcm, rate),
            Err(e) => return fail(e, 0.0),
        };
        let sample_wall_ms = now_wall_ms();
        let available = pcm.len() as f32 / rate as f32;
        let use_sec = seconds.min(available);
        super::log_line(format!(
            "recognize sample mode={} want={seconds:.2}s snapshot={snapshot_seconds:.2}s available={available:.2}s rate={rate} use={use_sec:.2}s since_mark={since_mark:?}",
            if since_mark.is_some() { "switch" } else { "recent" }
        ));
        if available < 1.5 {
            return fail(format!("缓冲中音频不足（{:.1}s），至少需要 1.5 秒", available), available);
        }
        let netease_len = ((use_sec * rate as f32).round() as usize).min(pcm.len());
        let netease_pcm = &pcm[pcm.len() - netease_len..];

        let (mut matched, matched_sec, tried_netease) = match self
            .identify_with_fallback(&settings, netease_pcm, rate, use_sec, &pcm, demote_provider)
            .await
        {
            Ok((Some(m), matched_sec, tried_netease)) => (m, matched_sec, tried_netease),
            Ok((None, _, _)) => return fail("未识别到歌曲".into(), use_sec),
            Err(e) => return fail(format!("识别失败: {e:#}"), use_sec),
        };
        // Shazam 偶尔不带 offset；仅当本次尚未尝试过网易云时才用网易云补偏移，避免刚失败就重复打。
        if matched.play_offset_ms.is_none()
            && !tried_netease
            && settings.enabled_recognizers().iter().any(|p| *p == "netease")
        {
            let short_sec = 6.0_f32.min(available);
            let short_len = ((short_sec * rate as f32).round() as usize).min(pcm.len());
            let short_pcm = &pcm[pcm.len() - short_len..];
            match netease::identify(&self.client, short_pcm, rate, short_sec).await {
                Ok(Some(extra)) if matched.title.trim().eq_ignore_ascii_case(extra.title.trim()) => {
                    if let Some(offset) = extra.play_offset_ms {
                        super::log_line(format!(
                            "recognize offset enrich provider=netease title={:?} play_offset_ms={} extra_duration_ms={:?}",
                            matched.title, offset, extra.duration_ms
                        ));
                        matched.play_offset_ms = Some(offset);
                        matched.duration_ms = matched.duration_ms.or(extra.duration_ms);
                        if matched.album.is_none() {
                            matched.album = extra.album;
                        }
                        if matched.cover_url.is_none() {
                            matched.cover_url = extra.cover_url;
                        }
                    } else {
                        super::log_line(format!(
                            "recognize offset enrich provider=netease result=no_offset title={:?}",
                            matched.title
                        ));
                    }
                }
                Ok(Some(extra)) => super::log_line(format!(
                    "recognize offset enrich ignored provider=netease title={:?} got={:?}",
                    matched.title, extra.title
                )),
                Ok(None) => super::log_line(format!(
                    "recognize offset enrich provider=netease result=no_match title={:?}",
                    matched.title
                )),
                Err(error) => super::log_line(format!(
                    "recognize offset enrich provider=netease result=error error={error:#}"
                )),
            }
        }
        let response_wall_ms = now_wall_ms();
        let elapsed_ms = (response_wall_ms - sample_wall_ms).max(0);
        super::log_line(format!(
            "recognize match provider={} title={:?} artist={:?} duration_ms={:?} play_offset_ms={:?} sample_wall_ms={sample_wall_ms} response_wall_ms={response_wall_ms} request_elapsed_ms={elapsed_ms} use={matched_sec:.2}s",
            matched.provider,
            matched.title,
            matched.artist,
            matched.duration_ms,
            matched.play_offset_ms
        ));
        let lyrics = self.lyrics.fetch(&self.client, &settings, &matched).await;
        let cover_color = cover_color::fetch_accent(&self.client, matched.cover_url.as_deref(), &self.cover_cache).await;
        // 第三方识曲（如 Shazam）可能不返回曲长，用歌词最后一行时间加 8 秒兜底，避免曲尾自动识别永久失效。
        let duration_ms = matched.duration_ms.or_else(|| {
            lyrics
                .as_ref()
                .and_then(|l| l.lines.last())
                .map(|line| line.time_ms + 8_000)
        });
        let active = ActiveLyric {
            title: matched.title.clone(),
            artist: matched.artist.clone(),
            album: matched.album.clone(),
            cover_url: matched.cover_url.clone(),
            cover_color,
            duration_ms,
            lines: lyrics.as_ref().map(|l| l.lines.clone()).unwrap_or_default(),
            anchor_offset_ms: matched.play_offset_ms.unwrap_or(0) + elapsed_ms,
            anchor_wall_ms: response_wall_ms,
            playing: true,
            source: "recognize".into(),
            has_trans: lyrics.as_ref().map(|l| l.has_trans).unwrap_or(false),
            has_roman: lyrics.as_ref().map(|l| l.has_roman).unwrap_or(false),
        };
        if let Ok(mut guard) = self.current_lyric.lock() {
            *guard = Some(active);
        }
        let message = if lyrics.is_none() { Some("已识别到歌曲，但未获取到歌词".into()) } else { None };
        RecognizeOutcome {
            matched: Some(matched),
            lyrics,
            sample_seconds: matched_sec,
            elapsed_ms: started.elapsed().as_millis() as u64,
            message,
        }
    }
}

fn resample_16k<'a>(slot: &'a mut Option<Vec<f32>>, pcm: &[f32], rate: u32) -> &'a [f32] {
    slot.get_or_insert_with(|| resample::resample_linear(pcm, rate, 16_000))
}

fn collect_provider(
    provider: &str,
    result: anyhow::Result<Option<Match>>,
    errors: &mut Vec<String>,
) -> Option<Match> {
    match result {
        Ok(Some(matched)) => Some(matched),
        Ok(None) => {
            super::log_line(format!("recognize provider={provider} result=no_match"));
            None
        }
        Err(error) => {
            super::log_line(format!(
                "recognize provider={provider} result=error error={error:#}"
            ));
            errors.push(format!("{provider}: {error:#}"));
            None
        }
    }
}

fn normalize_settings(s: &mut Settings) {
    s.sample_seconds = s.sample_seconds.clamp(1.5, 15.0);
    s.normalize_sources();
    if !s.desk_scale.is_finite() {
        s.desk_scale = 1.0;
    }
    s.desk_scale = s.desk_scale.clamp(0.5, 1.5);
    if !s.desk_opacity.is_finite() {
        s.desk_opacity = 1.0;
    }
    s.desk_opacity = s.desk_opacity.clamp(0.3, 1.0);
    if !matches!(s.desk_style.as_str(), "glass" | "light" | "outline" | "color" | "plain") {
        s.desk_style = "glass".into();
    }
    if !matches!(s.desk_align.as_str(), "left" | "center" | "right") {
        s.desk_align = "center".into();
    }
    s.desk_color = s.desk_color.trim().to_string();
    if s.desk_color.is_empty() {
        s.desk_color = "cover".into();
    }
    if !matches!(s.lyric_source.as_str(), "recognize" | "media" | "auto") {
        s.lyric_source = "recognize".into();
    }
    s.desk_font = settings::normalize_font_family(&s.desk_font);
    if !matches!(s.desk_motion.as_str(), "roll" | "blur" | "fade" | "none") {
        s.desk_motion = "roll".into();
    }
    s.taskbar_font_family = settings::normalize_font_family(&s.taskbar_font_family);
    if !matches!(s.taskbar_motion.as_str(), "slide" | "rise" | "fade" | "none") {
        s.taskbar_motion = "slide".into();
    }
    if !matches!(s.taskbar_style.as_str(), "glass" | "ceramic") {
        s.taskbar_style = "glass".into();
    }
    if !matches!(s.taskbar_pos.as_str(), "left" | "center" | "before_icons" | "after_icons" | "right" | "custom") {
        s.taskbar_pos = "after_icons".into();
    }
    if !matches!(s.taskbar_sub.as_str(), "none" | "trans" | "roman") {
        s.taskbar_sub = "trans".into();
    }
    s.normalize_taskbar();
}

fn merge_json(base: &mut serde_json::Value, patch: &serde_json::Value) {
    if let (Some(base_obj), Some(patch_obj)) = (base.as_object_mut(), patch.as_object()) {
        for (key, value) in patch_obj {
            if value.is_object() {
                if let Some(slot) = base_obj.get_mut(key) {
                    if slot.is_object() {
                        merge_json(slot, value);
                        continue;
                    }
                }
            }
            base_obj.insert(key.clone(), value.clone());
        }
    }
}

fn now_wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.stop_capture();
    }
}