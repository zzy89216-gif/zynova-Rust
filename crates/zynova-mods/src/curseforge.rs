// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! CurseForge API v1 客户端（<https://api.curseforge.com/v1>）。
//!
//! - 需要 API Key（`x-api-key` 请求头），由调用方从 `SecretsStore` 取出后经
//!   [`CurseForgeClient::with_api_key`] 注入，本模块不直接读取凭据；
//! - 未配置 Key 时返回带操作指引的错误（提示用户去设置里填写）；
//! - 响应缓存 `source = "curseforge"`，TTL 30 分钟；
//! - 文件的 SHA-1 不总是提供：缺失时下载任务**不带**哈希校验（诚实标注，不伪造）。

use std::path::Path;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zynova_core::safe_path;
use zynova_core::util::now_millis;
use zynova_core::{CoreError, CoreResult};
use zynova_download::TaskSpec;
use zynova_network::{HttpClient, RateLimiter};
use zynova_storage::Database;

use crate::cache;

/// CurseForge API v1 根地址。
pub const API_BASE: &str = "https://api.curseforge.com/v1";
/// Minecraft 在 CurseForge 的游戏 ID。
pub const GAME_ID_MINECRAFT: u32 = 432;
/// API Key 请求头名。
pub const API_KEY_HEADER: &str = "x-api-key";
/// CurseForge 哈希算法编号：1 = SHA-1。
pub const HASH_ALGO_SHA1: u8 = 1;
/// 搜索默认每页条数。
pub const DEFAULT_PAGE_SIZE: u32 = 25;
/// CurseForge 响应缓存 TTL：30 分钟。
pub const CACHE_TTL_MILLIS: i64 = cache::DEFAULT_TTL_MILLIS;
/// 官方文件直链规则前缀（`downloadUrl` 缺失时按此拼接）。
const FILE_DOWNLOAD_URL: &str = "https://www.curseforge.com/api/v1/mods";
/// 保守限速（官方未公布明确配额，取 2 次/秒 + 突发 5）。
const RATE_LIMIT_PER_SEC: f64 = 2.0;

/// 搜索排序字段（CurseForge `sortField`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CfSort {
    /// 官方精选。
    Featured,
    /// 热门度。
    Popularity,
    /// 最近更新。
    LastUpdated,
    /// 名称。
    Name,
    /// 作者。
    Author,
    /// 总下载量。
    TotalDownloads,
    /// 分类。
    Category,
    /// 游戏版本。
    GameVersion,
}

impl CfSort {
    /// 转成 API 的 `sortField` 数字。
    pub fn as_param(self) -> u32 {
        match self {
            CfSort::Featured => 1,
            CfSort::Popularity => 2,
            CfSort::LastUpdated => 3,
            CfSort::Name => 4,
            CfSort::Author => 5,
            CfSort::TotalDownloads => 6,
            CfSort::Category => 7,
            CfSort::GameVersion => 8,
        }
    }
}

/// 模组加载器类型（CurseForge `modLoaderType`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CfModLoaderType {
    /// Forge。
    Forge,
    /// Cauldron（遗留）。
    Cauldron,
    /// LiteLoader（遗留）。
    LiteLoader,
    /// Fabric。
    Fabric,
    /// Quilt。
    Quilt,
}

impl CfModLoaderType {
    /// 转成 API 的数字编号。
    pub fn as_param(self) -> u32 {
        match self {
            CfModLoaderType::Forge => 1,
            CfModLoaderType::Cauldron => 2,
            CfModLoaderType::LiteLoader => 3,
            CfModLoaderType::Fabric => 4,
            CfModLoaderType::Quilt => 5,
        }
    }
}

/// 文件哈希（`algo`：1 = SHA-1，见 [`HASH_ALGO_SHA1`]）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfHash {
    /// 哈希值（十六进制）。
    pub value: String,
    /// 算法编号。
    pub algo: u8,
}

/// 项目图标。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfLogo {
    /// 缩略图（优先展示）。
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    /// 原图。
    #[serde(default)]
    pub url: Option<String>,
}

/// 项目链接。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfLinks {
    /// 项目主页。
    #[serde(default)]
    pub website_url: Option<String>,
}

/// 项目（搜索结果 / 详情共用）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfProject {
    /// 项目数字 ID。
    pub id: u64,
    /// 项目名。
    pub name: String,
    /// 项目 slug。
    #[serde(default)]
    pub slug: Option<String>,
    /// 简介。
    #[serde(default)]
    pub summary: String,
    /// 总下载量。
    #[serde(default)]
    pub download_count: u64,
    /// 图标。
    #[serde(default)]
    pub logo: Option<CfLogo>,
    /// 项目链接。
    #[serde(default)]
    pub links: Option<CfLinks>,
}

impl CfProject {
    /// 图标地址（`thumbnailUrl` 优先，其次 `url`）。
    pub fn icon_url(&self) -> Option<&str> {
        let logo = self.logo.as_ref()?;
        logo.thumbnail_url.as_deref().or(logo.url.as_deref())
    }
}

/// 分页信息。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfPagination {
    /// 当前页起始下标。
    #[serde(default)]
    pub index: u32,
    /// 每页条数。
    #[serde(default)]
    pub page_size: u32,
    /// 本页结果数。
    #[serde(default)]
    pub result_count: u32,
    /// 过滤后的总条数。
    #[serde(default)]
    pub total_count: u32,
}

/// 搜索响应。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CfSearchResponse {
    /// 命中项目。
    #[serde(default)]
    pub data: Vec<CfProject>,
    /// 分页信息。
    #[serde(default)]
    pub pagination: CfPagination,
}

/// 通用响应包裹：CurseForge 把负载放在 `data` 字段。
#[derive(Debug, Clone, Deserialize)]
pub struct CfEnvelope<T> {
    /// 负载。
    pub data: T,
}

/// 文件（CurseForge 项目的可下载文件）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfFile {
    /// 文件 ID。
    pub id: u64,
    /// 展示名（可能含版本别名等修饰）。
    #[serde(default)]
    pub display_name: String,
    /// 实际文件名（部分文件缺失）。
    #[serde(default)]
    pub file_name: Option<String>,
    /// 直链（部分文件缺失，此时按官方直链规则拼接）。
    #[serde(default)]
    pub download_url: Option<String>,
    /// 文件大小（字节）。
    #[serde(default)]
    pub file_length: u64,
    /// 哈希列表（SHA-1 不总是提供）。
    #[serde(default)]
    pub hashes: Vec<CfHash>,
    /// 适用游戏版本（含 `Fabric` / `Forge` 等加载器标签）。
    #[serde(default)]
    pub game_versions: Vec<String>,
    /// 发布时间（ISO-8601 文本，不做强解析）。
    #[serde(default)]
    pub file_date: Option<String>,
}

impl CfFile {
    /// SHA-1 哈希（`algo == 1`）；缺失时返回 `None`。
    pub fn sha1(&self) -> Option<&str> {
        self.hashes
            .iter()
            .find(|h| h.algo == HASH_ALGO_SHA1)
            .map(|h| h.value.as_str())
    }

    /// 落盘文件名：优先 `fileName`，其次 `displayName`，兜底按文件 ID 生成。
    pub fn disk_filename(&self) -> String {
        match self.file_name.as_deref() {
            Some(name) if !name.is_empty() => name.to_string(),
            _ if !self.display_name.is_empty() => self.display_name.clone(),
            _ => format!("curseforge-{}.jar", self.id),
        }
    }

    /// 下载地址：优先 `downloadUrl`，缺失时按官方直链规则拼接。
    pub fn download_url_or_default(&self, mod_id: u64) -> String {
        match &self.download_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => format!("{FILE_DOWNLOAD_URL}/{mod_id}/files/{}/download", self.id),
        }
    }

    /// 生成下载任务（落盘到 `dest_dir/<文件名>`，分组标签 `curseforge`）。
    ///
    /// 诚实标注：CurseForge 的 SHA-1 不总是提供；缺失时任务**不带**哈希校验，
    /// 不伪造哈希值。
    pub fn download_task(&self, mod_id: u64, dest_dir: &Path) -> CoreResult<TaskSpec> {
        let name = self.disk_filename();
        let dest = safe_path::ensure_within(dest_dir, Path::new(&name))
            .map_err(|e| CoreError::game(format!("CurseForge 文件名不安全 `{name}`: {e}")))?;
        let mut task = TaskSpec::new(name.clone(), self.download_url_or_default(mod_id), dest)
            .with_tag("curseforge");
        if let Some(sha1) = self.sha1() {
            task = task.with_sha1(sha1.to_string());
        }
        if self.file_length > 0 {
            task = task.with_size(self.file_length);
        }
        Ok(task)
    }
}

/// 从文件列表里挑最新文件：CurseForge 文件 ID 单调递增，直接取 ID 最大者。
pub fn pick_latest_file(files: &[CfFile]) -> Option<&CfFile> {
    files.iter().max_by_key(|f| f.id)
}

/// 解析搜索响应 JSON（网络路径与缓存路径共用）。
pub fn parse_search(text: &str) -> CoreResult<CfSearchResponse> {
    serde_json::from_str(text)
        .map_err(|e| CoreError::game(format!("CurseForge 搜索响应解析失败: {e}")))
}

/// 解析单个项目响应 JSON（`{ "data": {...} }`）。
pub fn parse_project(text: &str) -> CoreResult<CfProject> {
    serde_json::from_str::<CfEnvelope<CfProject>>(text)
        .map(|env| env.data)
        .map_err(|e| CoreError::game(format!("CurseForge 项目响应解析失败: {e}")))
}

/// 解析文件列表响应 JSON（`{ "data": [...] }`）。
pub fn parse_files(text: &str) -> CoreResult<Vec<CfFile>> {
    serde_json::from_str::<CfEnvelope<Vec<CfFile>>>(text)
        .map(|env| env.data)
        .map_err(|e| CoreError::game(format!("CurseForge 文件响应解析失败: {e}")))
}

/// CurseForge 客户端。可在多个任务间共享（内部限速器线程安全）。
pub struct CurseForgeClient {
    http: HttpClient,
    limiter: Arc<RateLimiter>,
    api_key: Option<String>,
}

impl CurseForgeClient {
    /// 创建客户端；Key 稍后用 [`Self::with_api_key`] 注入。
    pub fn new(http: HttpClient) -> Self {
        Self {
            http,
            limiter: Arc::new(RateLimiter::new(RATE_LIMIT_PER_SEC, 5.0)),
            api_key: None,
        }
    }

    /// 注入 API Key（调用方应从 SecretsStore 读取后传入）。
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    /// 是否已配置非空 Key。
    pub fn has_api_key(&self) -> bool {
        self.api_key
            .as_deref()
            .map(str::trim)
            .is_some_and(|k| !k.is_empty())
    }

    /// 取 Key；未配置时返回带操作指引的错误。
    fn require_key(&self) -> CoreResult<&str> {
        self.api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| {
                CoreError::game(
                    "尚未配置 CurseForge API Key：请到 设置 → 密钥 中填入后重试（Modrinth 源无需 Key）",
                )
            })
    }

    /// 搜索项目（gameId 固定 Minecraft = 432）。
    ///
    /// - `class_id`：分类 ID（可选，如模组 / 整合包的 classId）；
    /// - `search_filter`：关键词（可传空串）；
    /// - `sort`：排序字段。
    pub async fn search(
        &self,
        class_id: Option<u32>,
        search_filter: &str,
        sort: CfSort,
    ) -> CoreResult<CfSearchResponse> {
        let mut pairs = vec![
            ("gameId".to_string(), GAME_ID_MINECRAFT.to_string()),
            ("searchFilter".to_string(), search_filter.to_string()),
            ("sortField".to_string(), sort.as_param().to_string()),
            ("sortOrder".to_string(), "desc".to_string()),
            ("pageSize".to_string(), DEFAULT_PAGE_SIZE.to_string()),
        ];
        if let Some(class_id) = class_id {
            pairs.push(("classId".to_string(), class_id.to_string()));
        }
        self.fetch_cached(None, "/mods/search", pairs, parse_search)
            .await
    }

    /// 搜索项目（带响应缓存，TTL 30 分钟）。
    pub async fn search_cached(
        &self,
        db: &Database,
        class_id: Option<u32>,
        search_filter: &str,
        sort: CfSort,
    ) -> CoreResult<CfSearchResponse> {
        let mut pairs = vec![
            ("gameId".to_string(), GAME_ID_MINECRAFT.to_string()),
            ("searchFilter".to_string(), search_filter.to_string()),
            ("sortField".to_string(), sort.as_param().to_string()),
            ("sortOrder".to_string(), "desc".to_string()),
            ("pageSize".to_string(), DEFAULT_PAGE_SIZE.to_string()),
        ];
        if let Some(class_id) = class_id {
            pairs.push(("classId".to_string(), class_id.to_string()));
        }
        self.fetch_cached(Some(db), "/mods/search", pairs, parse_search)
            .await
    }

    /// 获取项目详情（不带缓存）。
    pub async fn get_mod(&self, mod_id: u64) -> CoreResult<CfProject> {
        self.fetch_cached(None, &format!("/mods/{mod_id}"), Vec::new(), parse_project)
            .await
    }

    /// 获取项目详情（带缓存）。
    pub async fn get_mod_cached(&self, db: &Database, mod_id: u64) -> CoreResult<CfProject> {
        self.fetch_cached(
            Some(db),
            &format!("/mods/{mod_id}"),
            Vec::new(),
            parse_project,
        )
        .await
    }

    /// 获取项目文件列表（带缓存），用于 [`Self::get_latest_file`] 的底层调用。
    pub async fn get_files_cached(
        &self,
        db: &Database,
        mod_id: u64,
        game_version: &str,
        mod_loader: Option<CfModLoaderType>,
    ) -> CoreResult<Vec<CfFile>> {
        let mut pairs = vec![("gameVersion".to_string(), game_version.to_string())];
        if let Some(loader) = mod_loader {
            pairs.push(("modLoaderType".to_string(), loader.as_param().to_string()));
        }
        let path = format!("/mods/{mod_id}/files");
        self.fetch_cached(Some(db), &path, pairs, parse_files).await
    }

    /// 取某游戏版本（可选加载器过滤）下最新的文件。
    ///
    /// 选取规则：CurseForge 文件 ID 单调递增，取 ID 最大者（见 [`pick_latest_file`]）。
    pub async fn get_latest_file(
        &self,
        mod_id: u64,
        game_version: &str,
        mod_loader: Option<CfModLoaderType>,
    ) -> CoreResult<CfFile> {
        let mut pairs = vec![("gameVersion".to_string(), game_version.to_string())];
        if let Some(loader) = mod_loader {
            pairs.push(("modLoaderType".to_string(), loader.as_param().to_string()));
        }
        let path = format!("/mods/{mod_id}/files");
        let files = self.fetch_cached(None, &path, pairs, parse_files).await?;
        pick_latest_file(&files).cloned().ok_or_else(|| {
            CoreError::game(format!("CurseForge 项目 {mod_id} 在该版本下没有可用文件"))
        })
    }

    /// 统一的「缓存 → 限速 → 请求 → 解析 → 写缓存」流程。
    async fn fetch_cached<T, F>(
        &self,
        db: Option<&Database>,
        path: &str,
        pairs: Vec<(String, String)>,
        parse: F,
    ) -> CoreResult<T>
    where
        T: Serialize + DeserializeOwned,
        F: Fn(&str) -> CoreResult<T>,
    {
        let key = cache::cache_key(path, &pairs);
        let now = now_millis();
        if let Some(db) = db {
            if let Some(hit) =
                cache::get_cached::<T>(db, cache::SOURCE_CURSEFORGE, &key, CACHE_TTL_MILLIS, now)
            {
                tracing::debug!(key = %key, "CurseForge 缓存命中");
                return Ok(hit);
            }
        }
        let text = self.get_text(path, &pairs).await?;
        let parsed = parse(&text)?;
        if let Some(db) = db {
            if let Err(e) = cache::put_cached(db, cache::SOURCE_CURSEFORGE, &key, &parsed, now) {
                tracing::warn!(key = %key, error = %e, "CurseForge 响应缓存写入失败");
            }
        }
        Ok(parsed)
    }

    /// 发起 GET 请求（Key 校验 + 限速 + 空参数省略 + 状态码检查）。
    async fn get_text(&self, path: &str, pairs: &[(String, String)]) -> CoreResult<String> {
        let key = self.require_key()?;
        self.limiter.acquire(1.0).await;
        let url = format!("{API_BASE}{path}");
        let mut req = self.http.raw().get(&url).header(API_KEY_HEADER, key);
        for (k, v) in pairs {
            if !v.is_empty() {
                req = req.query(&[(k.as_str(), v.as_str())]);
            }
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(CoreError::network(format!(
                "CurseForge API 返回 {status}: {}",
                cache::truncate_for_error(&text)
            )));
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH_JSON: &str = r#"{
        "data": [
            {
                "id": 306612,
                "gameId": 432,
                "name": "JEI",
                "slug": "jei",
                "links": { "websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/jei" },
                "summary": "Just Enough Items",
                "downloadCount": 100000000,
                "logo": {
                    "thumbnailUrl": "https://media.forgecdn.net/avatars/thumb.png",
                    "url": "https://media.forgecdn.net/avatars/full.png"
                }
            }
        ],
        "pagination": { "index": 0, "pageSize": 25, "resultCount": 1, "totalCount": 1 }
    }"#;

    const FILES_JSON: &str = r#"{
        "data": [
            {
                "id": 4456789,
                "displayName": "jei-1.20.1-fabric-15.2.0.27.jar",
                "fileName": "jei-1.20.1-fabric-15.2.0.27.jar",
                "downloadUrl": "https://www.curseforge.com/api/v1/mods/238222/files/4456789/download",
                "fileDate": "2023-10-01T00:00:00.000Z",
                "fileLength": 1500000,
                "releaseType": 1,
                "gameVersions": ["1.20.1", "Fabric"],
                "hashes": [ { "value": "abcdef0123456789abcdef0123456789abcdef01", "algo": 1 } ]
            },
            {
                "id": 4456000,
                "displayName": "jei-old.jar",
                "fileName": "jei-old.jar",
                "fileDate": "2023-09-01T00:00:00.000Z",
                "fileLength": 1400000,
                "hashes": [ { "value": "md5hash", "algo": 2 } ]
            }
        ],
        "pagination": { "index": 0, "pageSize": 25, "resultCount": 2, "totalCount": 2 }
    }"#;

    #[test]
    fn parse_search_fixture() {
        let resp = parse_search(SEARCH_JSON).unwrap();
        assert_eq!(resp.data.len(), 1);
        assert_eq!(resp.pagination.total_count, 1);
        assert_eq!(resp.pagination.page_size, 25);
        let jei = &resp.data[0];
        assert_eq!(jei.id, 306612);
        assert_eq!(jei.name, "JEI");
        assert_eq!(jei.slug.as_deref(), Some("jei"));
        // 缩略图优先
        assert_eq!(
            jei.icon_url(),
            Some("https://media.forgecdn.net/avatars/thumb.png")
        );
    }

    #[test]
    fn parse_files_fixture_and_sha1_extraction() {
        let files = parse_files(FILES_JSON).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(
            files[0].sha1(),
            Some("abcdef0123456789abcdef0123456789abcdef01")
        );
        // 只有 MD5 时视为无 SHA-1
        assert_eq!(files[1].sha1(), None);
        // 文件 ID 单调递增，最大者最新
        assert_eq!(pick_latest_file(&files).unwrap().id, 4456789);
    }

    #[test]
    fn file_task_with_sha1_and_download_url() {
        let files = parse_files(FILES_JSON).unwrap();
        let base = Path::new("/data/instances/demo/.minecraft/mods");
        let task = files[0].download_task(238222, base).unwrap();
        assert_eq!(
            task.sha1.as_deref(),
            Some("abcdef0123456789abcdef0123456789abcdef01")
        );
        assert_eq!(task.expected_size, Some(1_500_000));
        assert_eq!(task.tag.as_deref(), Some("curseforge"));
        assert_eq!(
            task.sources[0],
            "https://www.curseforge.com/api/v1/mods/238222/files/4456789/download"
        );
        assert!(task.dest.starts_with(base));
        assert!(task.dest.ends_with("jei-1.20.1-fabric-15.2.0.27.jar"));
    }

    #[test]
    fn file_task_without_sha1_is_honest_and_builds_fallback_url() {
        let files = parse_files(FILES_JSON).unwrap();
        let base = Path::new("/data/instances/demo/.minecraft/mods");
        let task = files[1].download_task(238222, base).unwrap();
        // 诚实标注：没有 SHA-1 就不带校验，不伪造
        assert_eq!(task.sha1, None);
        // downloadUrl 缺失时按官方直链规则拼接
        assert_eq!(
            task.sources[0],
            "https://www.curseforge.com/api/v1/mods/238222/files/4456000/download"
        );
    }

    #[test]
    fn missing_api_key_gives_clear_error() {
        let http = HttpClient::new("zynova-rust-test").unwrap();
        let client = CurseForgeClient::new(http);
        assert!(!client.has_api_key());
        let err = client.require_key().unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("API Key"), "got: {msg}");
        assert!(msg.contains("设置"), "got: {msg}");

        let keyed =
            CurseForgeClient::new(HttpClient::new("zynova-rust-test").unwrap()).with_api_key("  ");
        assert!(!keyed.has_api_key());
        assert!(keyed.require_key().is_err());
    }

    #[test]
    fn sort_and_loader_param_values() {
        assert_eq!(CfSort::Featured.as_param(), 1);
        assert_eq!(CfSort::Popularity.as_param(), 2);
        assert_eq!(CfSort::TotalDownloads.as_param(), 6);
        assert_eq!(CfModLoaderType::Forge.as_param(), 1);
        assert_eq!(CfModLoaderType::Fabric.as_param(), 4);
        assert_eq!(CfModLoaderType::Quilt.as_param(), 5);
    }
}
