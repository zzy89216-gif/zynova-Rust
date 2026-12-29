// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 更新服务：检查、节流、下载任务接入。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tracing::info;
use zynova_core::{now_millis, CoreError, CoreResult};
use zynova_download::{DownloadEngine, Priority, TaskId, TaskSpec};
use zynova_network::HttpClient;
use zynova_storage::Database;

use crate::release::{is_newer, ReleaseInfo};
use zynova_core::links::{RELEASES_API, RELEASES_LATEST_API};

/// 检查更新节流缓存（存 kv）。
#[derive(Debug, Serialize, Deserialize)]
struct LastCheck {
    at: i64,
    latest_tag: String,
}

const KV_LAST_CHECK: &str = "update.last_check";

/// 更新服务。
pub struct UpdateService {
    client: HttpClient,
    db: Arc<Database>,
    current_version: String,
    /// 两次在线检查的最小间隔（毫秒）。
    min_interval_ms: i64,
}

impl UpdateService {
    /// `current_version` 通常传 CARGO_PKG_VERSION。
    pub fn new(client: HttpClient, db: Arc<Database>, current_version: impl Into<String>) -> Self {
        Self {
            client,
            db,
            current_version: current_version.into(),
            min_interval_ms: 6 * 3600 * 1000,
        }
    }

    /// 当前应用版本。
    pub fn current_version(&self) -> &str {
        &self.current_version
    }

    fn kv_last(&self) -> Option<LastCheck> {
        self.db
            .kv_get(KV_LAST_CHECK)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
    }

    /// 检查更新。
    ///
    /// - `force = false`：距上次检查不足 6 小时且远端无新版时，直接用缓存结论。
    /// - 返回 `Some(release)` 表示有新版本可下载。
    pub async fn check_for_update(&self, force: bool) -> CoreResult<Option<ReleaseInfo>> {
        if !force {
            if let Some(last) = self.kv_last() {
                let fresh = now_millis() - last.at < self.min_interval_ms;
                if fresh && !is_newer(&self.current_version, &last.latest_tag) {
                    info!(tag = %last.latest_tag, "使用缓存的更新检查结果：暂无更新");
                    return Ok(None);
                }
            }
        }
        let release = self.fetch_latest().await?;
        let record = LastCheck {
            at: now_millis(),
            latest_tag: release.tag_name.clone(),
        };
        let json = serde_json::to_string(&record).unwrap_or_default();
        let _ = self.db.kv_set(KV_LAST_CHECK, &json);
        if is_newer(&self.current_version, &release.tag_name) {
            info!(tag = %release.tag_name, "发现新版本");
            Ok(Some(release))
        } else {
            Ok(None)
        }
    }

    async fn fetch_latest(&self) -> CoreResult<ReleaseInfo> {
        let resp = self
            .client
            .raw()
            .get(RELEASES_LATEST_API)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(CoreError::network("仓库还没有发布任何 Release"));
        }
        if !status.is_success() {
            return Err(CoreError::network(format!("检查更新失败 HTTP {status}")));
        }
        Ok(resp.json::<ReleaseInfo>().await?)
    }

    /// 列出最近发布（关于页"历史版本"用）。
    pub async fn list_releases(&self, limit: u32) -> CoreResult<Vec<ReleaseInfo>> {
        let resp = self
            .client
            .raw()
            .get(format!("{RELEASES_API}?per_page={limit}"))
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(CoreError::network(format!(
                "获取版本列表失败 HTTP {}",
                resp.status()
            )));
        }
        Ok(resp.json::<Vec<ReleaseInfo>>().await?)
    }

    /// 把新版本 APK 交给下载引擎下载（高优先级，tag = app-update）。
    pub fn enqueue_apk_download(
        &self,
        engine: &DownloadEngine,
        release: &ReleaseInfo,
        dest_dir: &Path,
    ) -> CoreResult<TaskId> {
        let asset = release
            .apk_asset()
            .ok_or_else(|| CoreError::network("该 Release 没有 APK 附件"))?;
        let dest = dest_dir.join(&asset.name);
        let spec = TaskSpec::new(
            format!("ZyNova Rust {}", release.version()),
            asset.download_url.clone(),
            dest,
        )
        .with_size(asset.size)
        .with_priority(Priority::High)
        .with_tag("app-update");
        Ok(engine.enqueue(spec))
    }

    /// 下载完成后 APK 的落盘路径（平台层用它发起安装）。
    pub fn apk_path(&self, dest_dir: &Path, release: &ReleaseInfo) -> Option<PathBuf> {
        release.apk_asset().map(|a| dest_dir.join(&a.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn throttle_uses_cache_when_no_update() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        // 预置"刚刚检查过，最新 9.9.9"（比当前版本新很多但缓存说…不，
        // latest_tag 9.9.9 比当前新 → 缓存不短路，会继续在线检查。
        // 这里存"与当前相同"的 tag 来验证短路。
        let record = LastCheck {
            at: now_millis(),
            latest_tag: "v0.0.0".into(),
        };
        db.kv_set(KV_LAST_CHECK, &serde_json::to_string(&record).unwrap())
            .unwrap();
        let client = HttpClient::new("zynova-update-test").unwrap();
        let svc = UpdateService::new(client, db, "0.0.0");
        // 不 force：命中缓存，返回 None 且不发网络请求
        let result = svc.check_for_update(false).await.unwrap();
        assert!(result.is_none());
    }
}
