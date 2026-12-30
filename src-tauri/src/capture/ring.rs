//! 定长环形缓冲：保存设备原采样率下的单声道 f32 样本，默认 18 秒。
//!
//! 写满后覆盖最旧样本；内部自带互斥锁，可跨线程共享。

use std::sync::Mutex;

struct RingInner {
    buf: Vec<f32>,
    /// 下一个写入位置。
    write: usize,
    /// 当前有效样本数（未写满前 ≤ buf.len()）。
    count: usize,
    /// 累计写入样本数，用于标记某个时间点之后的新音频。
    total: u64,
}

impl RingInner {
    fn lock(inner: &Mutex<Self>) -> std::sync::MutexGuard<'_, Self> {
        inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 采集环形缓冲。
pub struct RingBuffer {
    inner: Mutex<RingInner>,
    capacity: usize,
    sample_rate: u32,
}

impl RingBuffer {
    /// 新建缓冲：容量 = `sample_rate × seconds`。
    pub fn new(sample_rate: u32, seconds: f32) -> Self {
        let capacity = (sample_rate as f32 * seconds).round() as usize;
        let capacity = capacity.max(1);
        Self {
            inner: Mutex::new(RingInner {
                buf: vec![0.0f32; capacity],
                write: 0,
                count: 0,
                total: 0,
            }),
            capacity,
            sample_rate,
        }
    }

    /// 18 秒默认缓冲。
    pub fn default_18s(sample_rate: u32) -> Self {
        Self::new(sample_rate, 18.0)
    }

    /// 压入一批样本；写满后覆盖最旧样本。
    pub fn push(&self, samples: &[f32]) {
        let mut inner = RingInner::lock(&self.inner);
        let len = inner.buf.len();
        for &s in samples {
            let idx = inner.write;
            inner.buf[idx] = s;
            inner.write = (idx + 1) % len;
            if inner.count < len {
                inner.count += 1;
            }
        }
        inner.total = inner.total.saturating_add(samples.len() as u64);
    }

    /// 当前有效样本数。
    pub fn len(&self) -> usize {
        RingInner::lock(&self.inner).count
    }

    /// 缓冲容量（样本数）。
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// 缓冲采样率（设备原采样率）。
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// 清空缓冲。
    pub fn clear(&self) {
        let mut inner = RingInner::lock(&self.inner);
        inner.write = 0;
        inner.count = 0;
        inner.buf.fill(0.0);
    }

    /// 按时间正序返回最近 `n_samples` 个样本；不足则返回已有全部。
    pub fn recent(&self, n_samples: usize) -> Vec<f32> {
        let inner = RingInner::lock(&self.inner);
        let take = n_samples.min(inner.count);
        if take == 0 {
            return Vec::new();
        }
        let len = inner.buf.len();
        // 最旧的保留样本位置：write 往前回退 take 个槽位。
        let start = (len + inner.write - take) % len;
        (0..take)
            .map(|i| inner.buf[(start + i) % len])
            .collect()
    }

    /// 按秒数取最近样本（按 `sample_rate` 换算）。
    pub fn recent_seconds(&self, secs: f32) -> Vec<f32> {
        let n = (self.sample_rate as f32 * secs).round() as usize;
        self.recent(n)
    }

    /// 当前累计写入样本数，可作为“此刻之后”的采样边界。
    pub fn mark(&self) -> u64 {
        RingInner::lock(&self.inner).total
    }

    /// 只取 `mark` 之后写入的样本，并最多保留最近 `max_secs` 秒。
    pub fn since_mark(&self, mark: u64, max_secs: f32) -> Vec<f32> {
        let inner = RingInner::lock(&self.inner);
        let oldest = inner.total.saturating_sub(inner.count as u64);
        let start = mark.max(oldest);
        let available = inner.total.saturating_sub(start) as usize;
        let max_n = (self.sample_rate as f32 * max_secs).round() as usize;
        let take = available.min(inner.count).min(max_n);
        if take == 0 {
            return Vec::new();
        }
        let len = inner.buf.len();
        let start_idx = (len + inner.write - take) % len;
        (0..take)
            .map(|i| inner.buf[(start_idx + i) % len])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_matches_18s_times_sample_rate() {
        let ring = RingBuffer::new(48_000, 18.0);
        assert_eq!(ring.capacity(), 48_000 * 18);
        assert_eq!(ring.sample_rate(), 48_000);
        assert_eq!(ring.len(), 0);
    }

    #[test]
    fn recent_returns_what_was_pushed_in_order() {
        let ring = RingBuffer::new(10, 1.0);
        ring.push(&[1.0, 2.0, 3.0]);
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.recent(10), vec![1.0, 2.0, 3.0]);
        // 不足量时返回已有全部。
        assert_eq!(ring.recent(2), vec![2.0, 3.0]);
    }

    #[test]
    fn wrap_around_keeps_newest_in_order() {
        let ring = RingBuffer::new(4, 1.0);
        // 容量 4，依次写入 1..=7；缓冲内最终应为 4,5,6,7。
        ring.push(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]);
        assert_eq!(ring.len(), 4);
        assert_eq!(ring.recent(4), vec![4.0, 5.0, 6.0, 7.0]);
        assert_eq!(ring.recent(2), vec![6.0, 7.0]);
    }

    #[test]
    fn clear_resets_buffer() {
        let ring = RingBuffer::new(4, 1.0);
        ring.push(&[1.0, 2.0]);
        ring.clear();
        assert_eq!(ring.len(), 0);
        assert!(ring.recent(4).is_empty());
    }

    #[test]
    fn recent_seconds_converts_by_sample_rate() {
        let ring = RingBuffer::new(100, 1.0);
        ring.push(&vec![0.5f32; 100]);
        assert_eq!(ring.recent_seconds(0.5).len(), 50);
    }

    #[test]
    fn since_mark_returns_only_newer_samples() {
        let ring = RingBuffer::new(10, 2.0);
        ring.push(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        let mark = ring.mark();
        ring.push(&[6.0, 7.0, 8.0]);
        assert_eq!(ring.since_mark(mark, 1.0), vec![6.0, 7.0, 8.0]);
        assert_eq!(ring.since_mark(mark, 0.2), vec![7.0, 8.0]);
        assert_eq!(ring.since_mark(ring.mark(), 1.0), Vec::<f32>::new());
    }

    #[test]
    fn since_mark_clamps_after_wrap() {
        let ring = RingBuffer::new(4, 1.0);
        ring.push(&[1.0, 2.0]);
        let mark = ring.mark();
        ring.push(&[3.0, 4.0, 5.0, 6.0, 7.0]);
        // 容量 4 时 mark 对应的旧样本已被覆盖，只能拿到当前保留的 4..7。
        assert_eq!(ring.since_mark(mark, 1.0), vec![4.0, 5.0, 6.0, 7.0]);
    }
}
