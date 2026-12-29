// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 令牌桶限速器：保护公共 API（Modrinth / Mojang 等）不被打爆。

use std::time::{Duration, Instant};

use parking_lot::Mutex;

#[derive(Debug)]
struct State {
    tokens: f64,
    last: Instant,
}

/// 令牌桶：`rate_per_sec` 为补充速率，`burst` 为桶容量。
pub struct RateLimiter {
    rate: f64,
    burst: f64,
    state: Mutex<State>,
}

impl RateLimiter {
    /// 创建限速器。
    pub fn new(rate_per_sec: f64, burst: f64) -> Self {
        Self {
            rate: rate_per_sec.max(0.001),
            burst: burst.max(1.0),
            state: Mutex::new(State {
                tokens: burst.max(1.0),
                last: Instant::now(),
            }),
        }
    }

    fn refill(&self) -> f64 {
        let mut st = self.state.lock();
        let now = Instant::now();
        let elapsed = now.duration_since(st.last).as_secs_f64();
        st.last = now;
        st.tokens = (st.tokens + elapsed * self.rate).min(self.burst);
        st.tokens
    }

    /// 立即尝试取 `tokens` 个令牌。
    pub fn try_acquire(&self, tokens: f64) -> bool {
        let available = self.refill();
        if available >= tokens {
            self.state.lock().tokens -= tokens;
            true
        } else {
            false
        }
    }

    /// 等待直到取到 `tokens` 个令牌。
    pub async fn acquire(&self, tokens: f64) {
        loop {
            if self.try_acquire(tokens) {
                return;
            }
            // 估算还需等待多久，但单次最多睡 200ms 以便及时响应变化。
            let deficit = tokens - self.refill();
            let wait = (deficit / self.rate).clamp(0.01, 0.2);
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_allows_immediate_then_blocks() {
        let rl = RateLimiter::new(2.0, 2.0);
        assert!(rl.try_acquire(2.0));
        assert!(!rl.try_acquire(1.0));
    }

    #[tokio::test]
    async fn acquire_waits_and_succeeds() {
        let rl = RateLimiter::new(20.0, 1.0);
        rl.acquire(1.0).await; // 先耗尽
        let start = Instant::now();
        rl.acquire(1.0).await; // 需要等 ~50ms
        assert!(start.elapsed() >= Duration::from_millis(30));
    }
}
