// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 主机健康度：按主机统计成功/失败与延迟（EMA），供多源下载择优。

use std::collections::HashMap;

use parking_lot::RwLock;

#[derive(Debug, Default, Clone)]
struct HostRecord {
    success: u64,
    failure: u64,
    ema_latency_ms: Option<f64>,
}

/// 主机健康度台账。分数 0（最好）~ 1（最差），无记录记 0.5（中性）。
#[derive(Debug, Default)]
pub struct HostHealth {
    records: RwLock<HashMap<String, HostRecord>>,
}

impl HostHealth {
    /// 记录一次成功及耗时。
    pub fn record_success(&self, host: &str, latency_ms: f64) {
        let mut records = self.records.write();
        let r = records.entry(host.to_string()).or_default();
        r.success += 1;
        r.ema_latency_ms = Some(match r.ema_latency_ms {
            Some(old) => old * 0.7 + latency_ms * 0.3,
            None => latency_ms,
        });
    }

    /// 记录一次失败。
    pub fn record_failure(&self, host: &str) {
        let mut records = self.records.write();
        records.entry(host.to_string()).or_default().failure += 1;
    }

    /// 主机得分，0 最好、1 最差。
    pub fn score(&self, host: &str) -> f64 {
        match self.records.read().get(host) {
            None => 0.5,
            Some(r) => {
                let total = (r.success + r.failure) as f64;
                let fail_rate = r.failure as f64 / total;
                let lat_norm = (r.ema_latency_ms.unwrap_or(5000.0) / 10_000.0).min(1.0);
                (fail_rate * 0.8 + lat_norm * 0.2).min(1.0)
            }
        }
    }

    /// 按得分升序（好 → 差）排列主机。
    pub fn rank<'a, I: IntoIterator<Item = &'a str>>(&self, hosts: I) -> Vec<String> {
        let mut scored: Vec<(f64, String)> = hosts
            .into_iter()
            .map(|h| (self.score(h), h.to_string()))
            .collect();
        scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().map(|(_, h)| h).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_raise_score() {
        let h = HostHealth::default();
        h.record_success("good.example", 100.0);
        for _ in 0..5 {
            h.record_failure("bad.example");
        }
        assert!(h.score("bad.example") > h.score("good.example"));
        assert_eq!(h.score("unknown.example"), 0.5);
    }

    #[test]
    fn rank_orders_healthy_first() {
        let h = HostHealth::default();
        h.record_success("fast.example", 50.0);
        h.record_failure("dead.example");
        h.record_failure("dead.example");
        let ranked = h.rank(["dead.example", "fast.example", "new.example"]);
        assert_eq!(ranked[0], "fast.example");
        assert_eq!(ranked[ranked.len() - 1], "dead.example");
    }
}
