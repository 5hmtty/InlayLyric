//! 采集会话：后台线程轮询 loopback 并写入环形缓冲。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::loopback::{is_device_lost, LoopbackCapture};
use super::ring::RingBuffer;

/// 采集会话最近一次状态。
#[derive(Debug, Clone, Default)]
pub struct CaptureStatus {
    /// 最近一次错误文本（采集线程退出或运行中报错时写入）；`None` 表示暂无错误。
    pub error: Option<String>,
    /// 最近一次错误是否属于设备失效（拔掉 / 切换默认设备等，见 [`is_device_lost`]）。
    pub device_lost: bool,
}

/// 后台采集会话。
///
/// `stop()` 置位退出标志并等待线程结束；采集线程不做自动重试，
/// 设备失效通过 [`CaptureStatus`] 暴露给上层。
pub struct CaptureSession {
    alive: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    status: Arc<Mutex<CaptureStatus>>,
    sample_rate: Arc<Mutex<Option<u32>>>,
    device_label: Arc<Mutex<Option<String>>>,
    last_packet: Arc<Mutex<Instant>>,
    last_audible: Arc<Mutex<Instant>>,
    /// 调用方持有的环形缓冲（会话内克隆一份用于压入样本）。
    _ring: Arc<Mutex<RingBuffer>>,
}

/// 取锁；锁中毒时恢复内层值。
fn lock_guard<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl CaptureSession {
    /// 启动采集线程：在指定输出端点上打开 loopback，约每 5 ms 取一次包压入环形缓冲。
    ///
    /// `device` 为端点名称 / ID，`None` / 空串用系统默认渲染端点（回退原因见
    /// [`LoopbackCapture::device_label`]）。
    pub fn start(
        device: Option<&str>,
        ring: Arc<Mutex<RingBuffer>>,
    ) -> anyhow::Result<Self> {
        let device: Option<String> = device.map(str::to_string);
        let alive = Arc::new(AtomicBool::new(true));
        let running = Arc::new(AtomicBool::new(true));
        let status = Arc::new(Mutex::new(CaptureStatus::default()));
        let sample_rate = Arc::new(Mutex::new(None::<u32>));
        let device_label = Arc::new(Mutex::new(None::<String>));
        let now = Instant::now();
        let last_packet = Arc::new(Mutex::new(now));
        let last_audible = Arc::new(Mutex::new(now));

        let (tx, rx) = std::sync::mpsc::channel::<anyhow::Result<()>>();

        let alive_t = alive.clone();
        let running_t = running.clone();
        let status_t = status.clone();
        let sr_t = sample_rate.clone();
        let label_t = device_label.clone();
        let last_packet_t = last_packet.clone();
        let last_audible_t = last_audible.clone();
        let ring_t = ring.clone();

        let handle = thread::Builder::new()
            .name("inlaylyric-capture".into())
            .spawn(move || {
                let mut cap = match LoopbackCapture::open(device.as_deref()) {
                    Ok(c) => {
                        let _ = tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e.context("failed to open loopback stream")));
                        return;
                    }
                };

                *sr_t.lock().unwrap_or_else(|p| p.into_inner()) = Some(cap.sample_rate());
                *label_t.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some(cap.device_label().to_string());

                while alive_t.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(5));
                    let samples = match cap.poll() {
                        Ok(s) => s,
                        Err(e) => {
                            let lost = is_device_lost(&e);
                            let mut st = lock_guard(&status_t);
                            st.error = Some(format!("{e:#}"));
                            st.device_lost = lost;
                            running_t.store(false, Ordering::SeqCst);
                            break;
                        }
                    };
                    if samples.is_empty() {
                        continue;
                    }
                    let now = Instant::now();
                    *lock_guard(&last_packet_t) = now;
                    if samples.iter().any(|s| s.abs() > 1e-5) {
                        *lock_guard(&last_audible_t) = now;
                    }
                    let r = lock_guard(&ring_t);
                    r.push(&samples);
                }

                cap.stop();
                running_t.store(false, Ordering::SeqCst);
            })?;

        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                alive.store(false, Ordering::SeqCst);
                running.store(false, Ordering::SeqCst);
                let _ = handle.join();
                return Err(e);
            }
            Err(_) => {
                alive.store(false, Ordering::SeqCst);
                running.store(false, Ordering::SeqCst);
                anyhow::bail!("loopback initialisation timed out (5s)");
            }
        }

        Ok(Self {
            alive,
            running,
            handle: Some(handle),
            status,
            sample_rate,
            device_label,
            last_packet,
            last_audible,
            _ring: ring,
        })
    }

    /// 采集线程是否仍在运行（出错退出 / 已 stop 后为 false）。
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// 最近一次采集状态（错误文本与是否设备失效）。
    pub fn status(&self) -> CaptureStatus {
        lock_guard(&self.status).clone()
    }

    /// 实际流的采样率（设备原采样率）；线程开流失败时为 `None`。
    pub fn sample_rate(&self) -> Option<u32> {
        *lock_guard(&self.sample_rate)
    }

    /// 实际使用的端点标签；线程开流失败时为 `None`。
    pub fn device_label(&self) -> Option<String> {
        lock_guard(&self.device_label).clone()
    }

    /// 距最近一次收到 WASAPI 数据包的时间（无播放时可能持续增长）。
    pub fn packet_idle(&self) -> Duration {
        lock_guard(&self.last_packet).elapsed()
    }

    /// 距最近一次收到非静音样本的时间。
    pub fn audible_idle(&self) -> Duration {
        lock_guard(&self.last_audible).elapsed()
    }

    /// 停止采集线程：置位退出标志，等待线程结束并 join。
    pub fn stop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        self.running.store(false, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.stop();
    }
}
