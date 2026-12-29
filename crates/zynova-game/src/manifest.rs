// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 官方版本清单（version_manifest_v2）的拉取与解析，以及 BMCLAPI 镜像 URL 重写。
//!
//! 清单地址：<https://piston-meta.mojang.com/mc/game/version_manifest_v2.json>；
//! 启用 BMCLAPI 时改用 <https://bmclapi2.bangbang93.com> 及其
//! `/libraries`、`/assets`、`/maven` 前缀（重写规则与 ZalithLauncher2 一致）。

use serde::{Deserialize, Serialize};
use zynova_core::{CoreError, CoreResult};

/// 官方版本清单地址。
pub const OFFICIAL_MANIFEST_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

/// BMCLAPI 镜像根地址（由 <https://bmclapi2.bangbang93.com> 提供）。
pub const BMCLAPI_BASE: &str = "https://bmclapi2.bangbang93.com";

/// BMCLAPI 版本清单地址。
pub const BMCLAPI_MANIFEST_URL: &str =
    "https://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json";

/// BMCLAPI 库（maven）镜像前缀，对应 `libraries.minecraft.net` 等库源。
pub const BMCLAPI_LIBRARIES: &str = "https://bmclapi2.bangbang93.com/libraries";

/// BMCLAPI 资产镜像前缀，对应 `resources.download.minecraft.net`。
pub const BMCLAPI_ASSETS: &str = "https://bmclapi2.bangbang93.com/assets";

/// BMCLAPI maven 镜像前缀，对应 Forge / Fabric / NeoForge 的 maven 仓库。
pub const BMCLAPI_MAVEN: &str = "https://bmclapi2.bangbang93.com/maven";

/// 官方库仓库根地址（无镜像时的默认库源）。
pub const OFFICIAL_LIBRARIES_BASE: &str = "https://libraries.minecraft.net/";

/// 版本清单地址。
pub fn manifest_url(use_mirror: bool) -> &'static str {
    if use_mirror {
        BMCLAPI_MANIFEST_URL
    } else {
        OFFICIAL_MANIFEST_URL
    }
}

/// 按需把官方源 URL 重写为 BMCLAPI 镜像 URL。
///
/// `use_mirror == false` 时原样返回。已知前缀之外的 URL 不做改写。
pub fn mirror_url(url: &str, use_mirror: bool) -> String {
    if !use_mirror {
        return url.to_string();
    }
    // 较长 / 更具体的前缀在前，避免被更短前缀抢先命中
    const RULES: [(&str, &str); 9] = [
        ("https://launchermeta.mojang.com", BMCLAPI_BASE),
        ("https://piston-meta.mojang.com", BMCLAPI_BASE),
        ("https://piston-data.mojang.com", BMCLAPI_BASE),
        ("https://launcher.mojang.com", BMCLAPI_BASE),
        ("https://libraries.minecraft.net", BMCLAPI_LIBRARIES),
        ("https://resources.download.minecraft.net", BMCLAPI_ASSETS),
        ("https://maven.minecraftforge.net", BMCLAPI_MAVEN),
        ("https://maven.fabricmc.net", BMCLAPI_MAVEN),
        ("https://maven.neoforged.net/releases", BMCLAPI_MAVEN),
    ];
    for (prefix, mirror) in RULES {
        if let Some(rest) = url.strip_prefix(prefix) {
            return format!("{mirror}{rest}");
        }
    }
    url.to_string()
}

/// 清单里的版本类型。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionType {
    /// 正式版。
    #[default]
    Release,
    /// 快照。
    Snapshot,
    /// 旧测试版（beta）。
    OldBeta,
    /// 旧测试版（alpha）。
    OldAlpha,
    /// 未知的新类型（宽容处理，不导致解析失败）。
    #[serde(other)]
    Unknown,
}

/// 清单的 `latest` 字段。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Latest {
    /// 最新正式版 ID。
    pub release: String,
    /// 最新快照 ID。
    pub snapshot: String,
}

/// 清单中的一个版本条目。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VersionEntry {
    /// 版本 ID。
    pub id: String,
    /// 版本类型。
    #[serde(rename = "type")]
    pub kind: VersionType,
    /// 该版本 JSON 的下载地址。
    pub url: String,
    /// 发布时间（RFC 3339）。
    #[serde(rename = "releaseTime")]
    pub release_time: String,
}

impl VersionEntry {
    /// 发布时间对应的 Unix 毫秒时间戳（解析失败返回 None）。
    pub fn release_time_unix_millis(&self) -> Option<i64> {
        chrono::DateTime::parse_from_rfc3339(&self.release_time)
            .ok()
            .map(|t| t.timestamp_millis())
    }
}

/// 版本清单（version_manifest_v2）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VersionManifest {
    /// `latest` 字段。
    pub latest: Latest,
    /// 全部版本条目（官方清单按发布时间倒序）。
    pub versions: Vec<VersionEntry>,
}

impl VersionManifest {
    /// 按 ID 查找版本条目。
    pub fn find(&self, id: &str) -> Option<&VersionEntry> {
        self.versions.iter().find(|v| v.id == id)
    }
}

/// 解析版本清单 JSON（宽容模式）。
pub fn parse_manifest(text: &str) -> CoreResult<VersionManifest> {
    serde_json::from_str(text).map_err(|e| CoreError::game(format!("版本清单解析失败: {e}")))
}

/// 拉取并解析版本清单。
///
/// `use_mirror` 为 `true` 时走 BMCLAPI 镜像。请求超时 30 秒。
pub async fn fetch_manifest(use_mirror: bool) -> CoreResult<VersionManifest> {
    let url = manifest_url(use_mirror);
    let client = reqwest::Client::builder()
        .user_agent(concat!("ZyNovaRust/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| CoreError::network(format!("构建 HTTP 客户端失败: {e}")))?;
    let text = client
        .get(url)
        .send()
        .await
        .map_err(|e| CoreError::network(format!("拉取版本清单失败: {e}")))?
        .error_for_status()
        .map_err(|e| CoreError::network(format!("版本清单响应异常: {e}")))?
        .text()
        .await
        .map_err(|e| CoreError::network(format!("读取版本清单失败: {e}")))?;
    parse_manifest(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures;

    #[test]
    fn parse_manifest_fixture() {
        let m = parse_manifest(test_fixtures::MANIFEST).unwrap();
        assert_eq!(m.latest.release, "1.20.1");
        assert_eq!(m.latest.snapshot, "23w31a");
        assert_eq!(m.versions.len(), 3);
        let v = m.find("1.20.1").unwrap();
        assert_eq!(v.kind, VersionType::Release);
        assert!(v.release_time_unix_millis().is_some());
        assert_eq!(m.find("23w31a").unwrap().kind, VersionType::Snapshot);
        assert_eq!(m.find("b1.7.3").unwrap().kind, VersionType::OldBeta);
        assert!(m.find("1.2.3-not-exist").is_none());
    }

    #[test]
    fn unknown_version_type_is_tolerated() {
        let m = parse_manifest(
            r#"{"latest":{"release":"x","snapshot":"y"},
                "versions":[{"id":"weird","type":"future_kind","url":"u","releaseTime":"2020-01-01T00:00:00+00:00"}]}"#,
        )
        .unwrap();
        assert_eq!(m.versions[0].kind, VersionType::Unknown);
    }

    #[test]
    fn mirror_rewrite_rules() {
        // 版本元数据（piston-meta / launchermeta）
        assert_eq!(
            mirror_url(
                "https://piston-meta.mojang.com/v1/packages/aa/1.20.1.json",
                true
            ),
            format!("{BMCLAPI_BASE}/v1/packages/aa/1.20.1.json")
        );
        assert_eq!(
            mirror_url(
                "https://launchermeta.mojang.com/v1/packages/bb/x.json",
                true
            ),
            format!("{BMCLAPI_BASE}/v1/packages/bb/x.json")
        );
        // 客户端 jar（piston-data）
        assert_eq!(
            mirror_url(
                "https://piston-data.mojang.com/v1/objects/cc/client.jar",
                true
            ),
            format!("{BMCLAPI_BASE}/v1/objects/cc/client.jar")
        );
        // 库
        assert_eq!(
            mirror_url("https://libraries.minecraft.net/com/mojang/a.jar", true),
            format!("{BMCLAPI_LIBRARIES}/com/mojang/a.jar")
        );
        // 资产
        assert_eq!(
            mirror_url("https://resources.download.minecraft.net/ab/abcdef", true),
            format!("{BMCLAPI_ASSETS}/ab/abcdef")
        );
        // 第三方 maven
        assert_eq!(
            mirror_url("https://maven.fabricmc.net/net/fabricmc/a.jar", true),
            format!("{BMCLAPI_MAVEN}/net/fabricmc/a.jar")
        );
        // 未知前缀不改写
        assert_eq!(
            mirror_url("https://example.com/a.jar", true),
            "https://example.com/a.jar"
        );
        // 不启用镜像时一律原样返回
        assert_eq!(
            mirror_url("https://piston-meta.mojang.com/a.json", false),
            "https://piston-meta.mojang.com/a.json"
        );
    }

    #[test]
    fn manifest_url_switches() {
        assert_eq!(manifest_url(false), OFFICIAL_MANIFEST_URL);
        assert_eq!(manifest_url(true), BMCLAPI_MANIFEST_URL);
    }

    #[test]
    fn bad_manifest_fails() {
        assert!(parse_manifest("not-json").is_err());
    }
}
