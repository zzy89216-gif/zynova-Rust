// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 重试策略：指数退避 + 抖动。

use std::time::Duration;

/// 重试参数。`delay(attempt)` 从 0 开始计。
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 5,
            base_delay_ms: 500,
            max_delay_ms: 15_000,
        }
    }
}

impl RetryPolicy {
    /// 第 `attempt` 次失败后的等待时长（attempt 从 0 起）。
    /// 指数增长，封顶 `max_delay_ms`，并带 ±20% 抖动避免踩踏。
    pub fn delay_for(&self, attempt: u32) -> Duration {
        let exp = self
            .base_delay_ms
            .saturating_mul(2u64.saturating_pow(attempt.min(16)));
        let capped = exp.min(self.max_delay_ms);
        let jitter = pseudo_random(u64::from(attempt) ^ 0x9E37_79B9_7F4A_7C15) % 41; // 0..=40
        let jittered = capped * (100 - 20 + jitter) / 100; // 80% ~ 120%
        Duration::from_millis(jittered.max(1))
    }
}

/// 确定性伪随机（xorshift64），避免引入 rand 依赖。
fn pseudo_random(seed: u64) -> u64 {
    let mut x = seed | 1;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_grow_and_cap() {
        let p = RetryPolicy::default();
        let d0 = p.delay_for(0);
        let d3 = p.delay_for(3);
        let d20 = p.delay_for(20);
        assert!(d0 <= d3);
        assert!(d3 <= d20);
        assert!(d20 <= Duration::from_millis(p.max_delay_ms * 120 / 100 + 1));
    }

    #[test]
    fn jitter_bounded() {
        let p = RetryPolicy {
            max_retries: 5,
            base_delay_ms: 1000,
            max_delay_ms: 1000,
        };
        for a in 0..6 {
            let ms = p.delay_for(a).as_millis();
            assert!((800..=1200).contains(&ms), "attempt {a}: {ms}ms");
        }
    }
}
