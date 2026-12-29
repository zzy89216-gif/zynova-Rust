// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 镜像源登记与健康度排序。

use serde::{Deserialize, Serialize};
use url::Url;

use crate::health::HostHealth;

/// 资源类别：不同类别允许不同的镜像集合。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResourceKind {
    /// Minecraft 官方（版本清单、资产、库）。
    Vanilla,
    /// Modrinth API 与 CDN。
    Modrinth,
    /// CurseForge API 与 CDN。
    CurseForge,
    /// 其它。
    Other,
}

/// 一个镜像源。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mirror {
    pub name: String,
    pub base_url: String,
    pub kind: ResourceKind,
    /// 数字越小越优先（健康度相同时生效）。
    pub priority: u32,
}

/// 镜像注册表 + 主机健康度。
pub struct MirrorRegistry {
    mirrors: RwLockVec,
    pub health: HostHealth,
}

type RwLockVec = parking_lot::RwLock<Vec<Mirror>>;

impl MirrorRegistry {
    /// 内置默认镜像。`use_bmclapi` 为国内网络优化开关。
    pub fn with_defaults(use_bmclapi: bool) -> Self {
        let mut mirrors = Vec::new();
        if use_bmclapi {
            mirrors.push(Mirror {
                name: "BMCLAPI（国内镜像）".into(),
                base_url: "https://bmclapi2.bangbang93.com".into(),
                kind: ResourceKind::Vanilla,
                priority: 0,
            });
        }
        mirrors.push(Mirror {
            name: "Mojang 官方".into(),
            base_url: "https://piston-meta.mojang.com".into(),
            kind: ResourceKind::Vanilla,
            priority: 100,
        });
        mirrors.push(Mirror {
            name: "Modrinth 官方".into(),
            base_url: "https://api.modrinth.com".into(),
            kind: ResourceKind::Modrinth,
            priority: 0,
        });
        mirrors.push(Mirror {
            name: "CurseForge 官方".into(),
            base_url: "https://api.curseforge.com".into(),
            kind: ResourceKind::CurseForge,
            priority: 0,
        });
        Self {
            mirrors: parking_lot::RwLock::new(mirrors),
            health: HostHealth::default(),
        }
    }

    /// 登记一个镜像。
    pub fn add(&self, mirror: Mirror) {
        self.mirrors.write().push(mirror);
    }

    /// 当前镜像列表（按类别过滤，priority 升序）。
    pub fn list(&self, kind: Option<ResourceKind>) -> Vec<Mirror> {
        let mut v: Vec<Mirror> = self
            .mirrors
            .read()
            .iter()
            .filter(|m| kind.is_none_or(|k| m.kind == k))
            .cloned()
            .collect();
        v.sort_by_key(|m| m.priority);
        v
    }

    /// 记录某个 URL 的访问结果（按主机归档）。
    pub fn record_url(&self, url: &str, success: bool, latency_ms: f64) {
        match host_of(url) {
            Some(host) if success => self.health.record_success(&host, latency_ms),
            Some(host) => self.health.record_failure(&host),
            None => {}
        }
    }

    /// 把候选 URL 按主机健康度升序重排（保持稳定）。
    pub fn rank_urls(&self, urls: &[String]) -> Vec<String> {
        let mut scored: Vec<(f64, usize, String)> = urls
            .iter()
            .enumerate()
            .map(|(i, u)| {
                (
                    self.health.score(&host_of(u).unwrap_or_default()),
                    i,
                    u.clone(),
                )
            })
            .collect();
        scored.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.1.cmp(&b.1))
        });
        scored.into_iter().map(|(_, _, u)| u).collect()
    }
}

/// 提取 URL 的主机名；解析失败返回空串（排到后面）。
pub fn host_of(url: &str) -> Option<String> {
    Url::parse(url).ok()?.host_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_contain_official_sources() {
        let reg = MirrorRegistry::with_defaults(false);
        let vanilla = reg.list(Some(ResourceKind::Vanilla));
        assert!(vanilla.iter().any(|m| m.base_url.contains("mojang.com")));
        assert!(!vanilla.iter().any(|m| m.base_url.contains("bmclapi")));

        let reg2 = MirrorRegistry::with_defaults(true);
        let vanilla2 = reg2.list(Some(ResourceKind::Vanilla));
        assert!(vanilla2.iter().any(|m| m.base_url.contains("bmclapi")));
    }

    #[test]
    fn rank_urls_prefers_healthy_host() {
        let reg = MirrorRegistry::with_defaults(false);
        reg.record_url("https://bad.example/a", false, 0.0);
        reg.record_url("https://bad.example/b", false, 0.0);
        reg.record_url("https://good.example/a", true, 30.0);
        let urls = vec![
            "https://bad.example/a".to_string(),
            "https://good.example/a".to_string(),
        ];
        let ranked = reg.rank_urls(&urls);
        assert_eq!(ranked[0], "https://good.example/a");
    }
}
