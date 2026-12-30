//! 本地识曲限流与源级熔断：单飞冷却、每源令牌桶与连续报错指数退避。

use std::collections::HashMap;
use std::time::{Duration, Instant};

const MANUAL_COOLDOWN: Duration = Duration::from_millis(1500);
const AUTO_COOLDOWN: Duration = Duration::from_secs(4);
const CIRCUIT_BACKOFF_SECS: [u64; 3] = [60, 180, 600];
const CONSECUTIVE_ERR_THRESHOLD: u32 = 3;

#[derive(Debug, Clone)]
struct ProviderBucket {
    tokens: f64,
    last_refill: Instant,
    consecutive_errors: u32,
    trip_level: usize,
    blocked_until: Option<Instant>,
}

/// 本地限流器：按源维护令牌桶与熔断窗口，按触发类型维护全局冷却。
#[derive(Debug, Default)]
pub struct RateLimiter {
    buckets: HashMap<String, ProviderBucket>,
    last_manual: Option<Instant>,
    last_auto: Option<Instant>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 检查触发冷却；通过时记录本次触发时刻，未过冷却返回剩余等待时长。
    pub fn try_trigger(&mut self, manual: bool, now: Instant) -> Result<(), Duration> {
        let (slot, min_gap) = if manual {
            (&mut self.last_manual, MANUAL_COOLDOWN)
        } else {
            (&mut self.last_auto, AUTO_COOLDOWN)
        };
        if let Some(prev) = *slot {
            let elapsed = now.saturating_duration_since(prev);
            if elapsed < min_gap {
                return Err(min_gap - elapsed);
            }
        }
        *slot = Some(now);
        Ok(())
    }

    /// 为指定识别源申请一次调用配额；熔断中或令牌耗尽返回跳过原因。
    pub fn try_acquire_provider(
        &mut self,
        provider: &str,
        rate_per_hour: u32,
        now: Instant,
    ) -> Result<(), &'static str> {
        let rate = rate_per_hour.max(6) as f64;
        let burst = (rate / 10.0).clamp(3.0, 8.0);
        let refill_per_sec = rate / 3600.0;

        let bucket = self
            .buckets
            .entry(provider.to_string())
            .or_insert_with(|| ProviderBucket {
                tokens: burst,
                last_refill: now,
                consecutive_errors: 0,
                trip_level: 0,
                blocked_until: None,
            });

        if let Some(until) = bucket.blocked_until {
            if now < until {
                return Err("circuit_open");
            }
            bucket.blocked_until = None;
        }

        let dt = now.saturating_duration_since(bucket.last_refill).as_secs_f64();
        if dt > 0.0 {
            bucket.tokens = (bucket.tokens + dt * refill_per_sec).min(burst);
            bucket.last_refill = now;
        }

        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            Err("rate_limited")
        }
    }

    /// 识别源请求正常返回（无论是否命中），复位连续报错与熔断状态。
    pub fn record_ok(&mut self, provider: &str) {
        if let Some(bucket) = self.buckets.get_mut(provider) {
            bucket.consecutive_errors = 0;
            bucket.trip_level = 0;
            bucket.blocked_until = None;
        }
    }

    /// 记录识别源请求异常；命中 429/403 或连续失败达到阈值时开启指数退避熔断。
    pub fn record_error(&mut self, provider: &str, hard_limit: bool, now: Instant) -> Option<u64> {
        let bucket = self
            .buckets
            .entry(provider.to_string())
            .or_insert_with(|| ProviderBucket {
                tokens: 3.0,
                last_refill: now,
                consecutive_errors: 0,
                trip_level: 0,
                blocked_until: None,
            });
        bucket.consecutive_errors = bucket.consecutive_errors.saturating_add(1);
        if hard_limit || bucket.consecutive_errors >= CONSECUTIVE_ERR_THRESHOLD {
            let idx = bucket.trip_level.min(CIRCUIT_BACKOFF_SECS.len() - 1);
            let secs = CIRCUIT_BACKOFF_SECS[idx];
            bucket.blocked_until = Some(now + Duration::from_secs(secs));
            bucket.trip_level = (bucket.trip_level + 1).min(CIRCUIT_BACKOFF_SECS.len() - 1);
            bucket.consecutive_errors = 0;
            return Some(secs);
        }
        None
    }
}

/// 判断错误信息是否包含服务端限流或封禁信号（HTTP 429 / 403）。
pub fn is_hard_rate_limit(err_text: &str) -> bool {
    let lower = err_text.to_ascii_lowercase();
    lower.contains("429")
        || lower.contains("403")
        || lower.contains("too many requests")
        || lower.contains("rate limit")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_bucket_limits_burst_and_refills() {
        let mut rl = RateLimiter::new();
        let t0 = Instant::now();
        // 60/hour => burst = 6
        for _ in 0..6 {
            assert_eq!(rl.try_acquire_provider("netease", 60, t0), Ok(()));
        }
        assert_eq!(rl.try_acquire_provider("netease", 60, t0), Err("rate_limited"));
        // 60s 后补回 1 个令牌
        let t1 = t0 + Duration::from_secs(60);
        assert_eq!(rl.try_acquire_provider("netease", 60, t1), Ok(()));
        assert_eq!(rl.try_acquire_provider("netease", 60, t1), Err("rate_limited"));
    }

    #[test]
    fn circuit_breaker_trips_on_hard_limit_and_consecutive_errors() {
        let mut rl = RateLimiter::new();
        let t0 = Instant::now();
        assert_eq!(rl.record_error("shazam", true, t0), Some(60));
        assert_eq!(rl.try_acquire_provider("shazam", 60, t0 + Duration::from_secs(10)), Err("circuit_open"));
        // 60s 后恢复并再次硬限流，退避升至 180s
        let t1 = t0 + Duration::from_secs(61);
        assert_eq!(rl.try_acquire_provider("shazam", 60, t1), Ok(()));
        assert_eq!(rl.record_error("shazam", true, t1), Some(180));

        // 连续 3 次普通错误触发熔断，成功后复位
        assert_eq!(rl.record_error("qq", false, t0), None);
        assert_eq!(rl.record_error("qq", false, t0), None);
        assert_eq!(rl.record_error("qq", false, t0), Some(60));
        rl.record_ok("qq");
        assert_eq!(rl.try_acquire_provider("qq", 60, t0 + Duration::from_secs(1)), Ok(()));
    }

    #[test]
    fn trigger_cooldown_separates_manual_and_auto() {
        let mut rl = RateLimiter::new();
        let t0 = Instant::now();
        assert!(rl.try_trigger(true, t0).is_ok());
        assert!(rl.try_trigger(true, t0 + Duration::from_millis(500)).is_err());
        assert!(rl.try_trigger(true, t0 + Duration::from_millis(1600)).is_ok());

        assert!(rl.try_trigger(false, t0).is_ok());
        assert!(rl.try_trigger(false, t0 + Duration::from_secs(2)).is_err());
        assert!(rl.try_trigger(false, t0 + Duration::from_secs(5)).is_ok());
    }
}
