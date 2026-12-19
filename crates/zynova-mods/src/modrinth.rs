//! Modrinth API v2 客户端（<https://api.modrinth.com/v2>）。
//!
//! - 搜索 / 项目详情 / 版本列表；
//! - 版本主文件 → [`TaskSpec`] 下载任务（带 SHA-1 与大小校验）；
//! - 响应缓存（`source = "modrinth"`，TTL 30 分钟）+ 官方限速（300 次/分钟）。
//!
//! 传输与解析分离：`parse_*` 纯函数可在不联网的情况下用内嵌 fixture 测试；
//! 带缓存的方法把原始响应文本存入 [`crate::cache`]，命中后走同一解析路径。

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

/// Modrinth API v2 根地址。
pub const API_BASE: &str = "https://api.modrinth.com/v2";
/// Modrinth 官方限速：300 次请求/分钟，按 5 次/秒补充令牌（突发容量 10）。
pub const RATE_LIMIT_PER_SEC: f64 = 5.0;
/// Modrinth 响应缓存 TTL：30 分钟。
pub const CACHE_TTL_MILLIS: i64 = cache::DEFAULT_TTL_MILLIS;

/// 搜索请求参数。
#[derive(Debug, Clone)]
pub struct SearchRequest {
    /// 搜索关键词（空串表示浏览全部）。
    pub query: String,
    /// 过滤条件（Modrinth facets，形如 `[["project_type:mod"], ["versions:1.20.1"]]`）。
    pub facets: Option<Vec<Vec<String>>>,
    /// 返回条数上限。
    pub limit: u32,
    /// 分页偏移。
    pub offset: u32,
    /// 排序方式：`relevance` / `downloads` / `newest` / `updated`。
    pub index: Option<String>,
}

impl SearchRequest {
    /// 创建请求：默认 `limit = 20`、`offset = 0`。
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            facets: None,
            limit: 20,
            offset: 0,
            index: None,
        }
    }

    /// 设置 facets 过滤条件。
    pub fn with_facets(mut self, facets: Vec<Vec<String>>) -> Self {
        self.facets = Some(facets);
        self
    }

    /// 按项目类型过滤的便捷方法（`mod` / `resourcepack` / `shader` / `modpack`）。
    pub fn with_project_type(self, project_type: &str) -> Self {
        self.with_facets(vec![vec![format!("project_type:{project_type}")]])
    }

    /// 设置返回条数上限。
    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = limit;
        self
    }

    /// 设置分页偏移。
    pub fn with_offset(mut self, offset: u32) -> Self {
        self.offset = offset;
        self
    }

    /// 设置排序方式。
    pub fn with_index(mut self, index: impl Into<String>) -> Self {
        self.index = Some(index.into());
        self
    }

    /// 生成请求查询参数（缓存键也用它生成；空值参数省略）。
    pub fn query_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("limit".to_string(), self.limit.to_string()),
            ("offset".to_string(), self.offset.to_string()),
            ("query".to_string(), self.query.clone()),
        ];
        if let Some(facets) = &self.facets {
            let json = serde_json::to_string(facets).unwrap_or_default();
            if !json.is_empty() {
                pairs.push(("facets".to_string(), json));
            }
        }
        if let Some(index) = &self.index {
            if !index.is_empty() {
                pairs.push(("index".to_string(), index.clone()));
            }
        }
        pairs
    }
}

/// 搜索结果条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    /// 项目 slug（如 `sodium`）。
    pub slug: String,
    /// 项目标题。
    pub title: String,
    /// 项目简介。
    pub description: String,
    /// 项目类型：`mod` / `resourcepack` / `shader` / `modpack`。
    pub project_type: String,
    /// 下载次数。
    pub downloads: u64,
    /// 图标地址（可能缺失）。
    pub icon_url: Option<String>,
    /// 项目 ID（base62）。
    pub project_id: String,
}

/// 搜索响应。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    /// 命中条目。
    #[serde(default)]
    pub hits: Vec<SearchHit>,
    /// 过滤后的总条数（分页用）。
    #[serde(default)]
    pub total: u64,
}

/// 项目详情（`GET /project/{id}`）。
///
/// 有意不包含 `body`（项目主页富文本可能非常大，启动器用不到）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    /// 项目 slug。
    pub slug: String,
    /// 项目标题。
    pub title: String,
    /// 项目简介。
    pub description: String,
    /// 项目类型。
    pub project_type: String,
    /// 下载次数。
    pub downloads: u64,
    /// 图标地址（可能缺失）。
    pub icon_url: Option<String>,
    /// 项目 ID（base62）。
    pub project_id: String,
}

/// 版本文件哈希。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileHashes {
    /// SHA-1（缺失时下载任务不做哈希校验）。
    #[serde(default)]
    pub sha1: Option<String>,
    /// SHA-512。
    #[serde(default)]
    pub sha512: Option<String>,
}

/// 版本的可下载文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionFile {
    /// 下载地址。
    pub url: String,
    /// 文件名。
    pub filename: String,
    /// 文件大小（字节）。
    #[serde(default)]
    pub size: u64,
    /// 哈希。
    #[serde(default)]
    pub hashes: FileHashes,
    /// 是否为主文件（每个版本通常恰有一个主文件）。
    #[serde(default)]
    pub primary: bool,
}

/// 依赖类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DependencyType {
    /// 必需依赖。
    Required,
    /// 可选依赖。
    Optional,
    /// 与该依赖互斥（不兼容）。
    Incompatible,
    /// 其它未知类型（向前兼容，不参与解析）。
    #[serde(other)]
    Other,
}

/// 版本依赖声明。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dependency {
    /// 依赖的项目 ID（少数依赖只有 `version_id`，此字段缺失）。
    #[serde(default)]
    pub project_id: Option<String>,
    /// 依赖的具体版本 ID。
    #[serde(default)]
    pub version_id: Option<String>,
    /// 依赖类型。
    #[serde(rename = "dependency_type")]
    pub dependency_type: DependencyType,
}

/// 项目版本（`GET /project/{id}/version` 的元素）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    /// 版本 ID（base62）。
    pub id: String,
    /// 所属项目 ID。
    #[serde(default)]
    pub project_id: String,
    /// 版本号。
    pub version_number: String,
    /// 发布渠道：`release` / `beta` / `alpha`。
    #[serde(default)]
    pub version_type: String,
    /// 支持的游戏版本。
    #[serde(default)]
    pub game_versions: Vec<String>,
    /// 支持的加载器（`fabric` / `forge` / `quilt` / `neoforge`…）。
    #[serde(default)]
    pub loaders: Vec<String>,
    /// 可下载文件列表。
    #[serde(default)]
    pub files: Vec<VersionFile>,
    /// 依赖声明。
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
}

impl Version {
    /// 本版本的主文件（优先 `primary = true`，否则回退第一个文件）。
    pub fn primary_file(&self) -> Option<&VersionFile> {
        primary_file(&self.files)
    }
}

/// 从文件列表里选主文件（优先 `primary = true`，否则回退第一个）。
pub fn primary_file(files: &[VersionFile]) -> Option<&VersionFile> {
    files.iter().find(|f| f.primary).or_else(|| files.first())
}

impl VersionFile {
    /// 生成下载任务：落盘到 `dest_dir/<filename>`，带 SHA-1 与大小校验。
    ///
    /// 文件名经过路径安全校验，包含 `..` 等穿越片段的非法名直接报错。
    pub fn download_task(&self, dest_dir: &Path) -> CoreResult<TaskSpec> {
        let dest = safe_path::ensure_within(dest_dir, Path::new(&self.filename)).map_err(|e| {
            CoreError::game(format!("Modrinth 文件名不安全 `{}`: {e}", self.filename))
        })?;
        let mut task =
            TaskSpec::new(self.filename.clone(), self.url.clone(), dest).with_tag("modrinth");
        if let Some(sha1) = &self.hashes.sha1 {
            task = task.with_sha1(sha1.clone());
        }
        if self.size > 0 {
            task = task.with_size(self.size);
        }
        Ok(task)
    }
}

/// 解析搜索响应 JSON（网络路径与缓存路径共用）。
pub fn parse_search(text: &str) -> CoreResult<SearchResponse> {
    serde_json::from_str(text).map_err(|e| CoreError::game(format!("Modrinth 搜索响应解析失败: {e}")))
}

/// 解析项目详情响应 JSON。
pub fn parse_project(text: &str) -> CoreResult<Project> {
    serde_json::from_str(text)
        .map_err(|e| CoreError::game(format!("Modrinth 项目响应解析失败: {e}")))
}

/// 解析版本列表响应 JSON。
pub fn parse_versions(text: &str) -> CoreResult<Vec<Version>> {
    serde_json::from_str(text)
        .map_err(|e| CoreError::game(format!("Modrinth 版本响应解析失败: {e}")))
}

/// Modrinth 客户端。可在多个任务间共享（内部限速器线程安全）。
pub struct ModrinthClient {
    http: HttpClient,
    limiter: Arc<RateLimiter>,
}

impl ModrinthClient {
    /// 创建客户端；`http` 复用应用级共享客户端（已带 UA 与超时）。
    pub fn new(http: HttpClient) -> Self {
        Self {
            http,
            limiter: Arc::new(RateLimiter::new(RATE_LIMIT_PER_SEC, 10.0)),
        }
    }

    /// 搜索（不带缓存）。
    pub async fn search(&self, req: &SearchRequest) -> CoreResult<SearchResponse> {
        self.fetch_cached(None, "/search", req.query_pairs(), parse_search)
            .await
    }

    /// 搜索（带响应缓存，TTL 30 分钟）。
    pub async fn search_cached(
        &self,
        db: &Database,
        req: &SearchRequest,
    ) -> CoreResult<SearchResponse> {
        self.fetch_cached(Some(db), "/search", req.query_pairs(), parse_search)
            .await
    }

    /// 获取项目详情（不带缓存）。
    pub async fn get_project(&self, id: &str) -> CoreResult<Project> {
        self.fetch_cached(None, &format!("/project/{id}"), Vec::new(), parse_project)
            .await
    }

    /// 获取项目详情（带缓存）。
    pub async fn get_project_cached(&self, db: &Database, id: &str) -> CoreResult<Project> {
        self.fetch_cached(
            Some(db),
            &format!("/project/{id}"),
            Vec::new(),
            parse_project,
        )
        .await
    }

    /// 获取项目版本列表（不带缓存）；`loaders` / `game_versions` 为空时不加过滤。
    pub async fn get_versions(
        &self,
        project_id: &str,
        loaders: &[String],
        game_versions: &[String],
    ) -> CoreResult<Vec<Version>> {
        self.get_versions_cached(None, project_id, loaders, game_versions)
            .await
    }

    /// 获取项目版本列表（带缓存）。
    pub async fn get_versions_cached(
        &self,
        db: &Database,
        project_id: &str,
        loaders: &[String],
        game_versions: &[String],
    ) -> CoreResult<Vec<Version>> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        if !loaders.is_empty() {
            let json = serde_json::to_string(loaders).unwrap_or_default();
            pairs.push(("loaders".to_string(), json));
        }
        if !game_versions.is_empty() {
            let json = serde_json::to_string(game_versions).unwrap_or_default();
            pairs.push(("game_versions".to_string(), json));
        }
        let path = format!("/project/{project_id}/version");
        self.fetch_cached(Some(db), &path, pairs, parse_versions).await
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
                cache::get_cached::<T>(db, cache::SOURCE_MODRINTH, &key, CACHE_TTL_MILLIS, now)
            {
                tracing::debug!(key = %key, "Modrinth 缓存命中");
                return Ok(hit);
            }
        }
        let text = self.get_text(path, &pairs).await?;
        let parsed = parse(&text)?;
        if let Some(db) = db {
            if let Err(e) = cache::put_cached(db, cache::SOURCE_MODRINTH, &key, &parsed, now) {
                tracing::warn!(key = %key, error = %e, "Modrinth 响应缓存写入失败");
            }
        }
        Ok(parsed)
    }

    /// 发起 GET 请求（限速 + 空参数省略 + 状态码检查），返回响应文本。
    async fn get_text(&self, path: &str, pairs: &[(String, String)]) -> CoreResult<String> {
        self.limiter.acquire(1.0).await;
        let url = format!("{API_BASE}{path}");
        let mut req = self.http.raw().get(&url);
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
                "Modrinth API 返回 {status}: {}",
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
        "hits": [
            {
                "slug": "sodium",
                "title": "Sodium",
                "description": "A modern rendering engine",
                "project_type": "mod",
                "downloads": 4200000,
                "icon_url": "https://cdn.modrinth.com/sodium.png",
                "project_id": "AANobbMI",
                "author": "jellysquid3",
                "categories": ["optimization"],
                "versions": ["1.20.1"]
            },
            {
                "slug": "fabric-api",
                "title": "Fabric API",
                "description": "Essential hooks for modding with Fabric",
                "project_type": "mod",
                "downloads": 1000000,
                "icon_url": null,
                "project_id": "P7dR8mSH"
            }
        ],
        "total": 2
    }"#;

    const VERSIONS_JSON: &str = r#"[
        {
            "id": "vV1sIonA",
            "project_id": "AANobbMI",
            "name": "Sodium 0.5.3",
            "version_number": "0.5.3",
            "changelog": "a very long changelog that must be ignored",
            "dependencies": [
                { "version_id": "depVer1", "project_id": "P7dR8mSH", "dependency_type": "required" },
                { "version_id": "depVer2", "project_id": "optional1", "dependency_type": "optional" },
                { "version_id": "depVer3", "project_id": "badmod1", "dependency_type": "incompatible" },
                { "version_id": "depVer4", "project_id": "embedded1", "dependency_type": "embedded" }
            ],
            "game_versions": ["1.20.1", "1.20.2"],
            "version_type": "release",
            "loaders": ["fabric"],
            "featured": true,
            "status": "listed",
            "author_id": "author1",
            "date_published": "2023-10-01T00:00:00Z",
            "downloads": 12345,
            "files": [
                {
                    "url": "https://cdn.modrinth.com/data/AANobbMI/versions/vV1sIonA/sodium-0.5.3.jar",
                    "filename": "sodium-0.5.3.jar",
                    "primary": true,
                    "size": 1024,
                    "hashes": {
                        "sha1": "0123456789abcdef0123456789abcdef01234567",
                        "sha512": "ff"
                    }
                }
            ]
        }
    ]"#;

    #[test]
    fn parse_search_fixture() {
        let resp = parse_search(SEARCH_JSON).unwrap();
        assert_eq!(resp.total, 2);
        assert_eq!(resp.hits.len(), 2);
        let sodium = &resp.hits[0];
        assert_eq!(sodium.slug, "sodium");
        assert_eq!(sodium.title, "Sodium");
        assert_eq!(sodium.project_type, "mod");
        assert_eq!(sodium.downloads, 4_200_000);
        assert_eq!(sodium.project_id, "AANobbMI");
        assert!(sodium.icon_url.is_some());
        assert!(resp.hits[1].icon_url.is_none());
    }

    #[test]
    fn parse_versions_fixture_and_dependency_types() {
        let versions = parse_versions(VERSIONS_JSON).unwrap();
        assert_eq!(versions.len(), 1);
        let v = &versions[0];
        assert_eq!(v.version_number, "0.5.3");
        assert_eq!(v.version_type, "release");
        assert_eq!(v.loaders, vec!["fabric".to_string()]);
        assert!(v.game_versions.contains(&"1.20.1".to_string()));
        let types: Vec<DependencyType> =
            v.dependencies.iter().map(|d| d.dependency_type).collect();
        assert_eq!(
            types,
            vec![
                DependencyType::Required,
                DependencyType::Optional,
                DependencyType::Incompatible,
                DependencyType::Other,
            ]
        );
        assert_eq!(
            v.dependencies[0].project_id.as_deref(),
            Some("P7dR8mSH")
        );
    }

    #[test]
    fn primary_file_prefers_primary_and_falls_back() {
        let versions = parse_versions(VERSIONS_JSON).unwrap();
        let v = &versions[0];
        let primary = v.primary_file().unwrap();
        assert_eq!(primary.filename, "sodium-0.5.3.jar");
        assert_eq!(
            primary.hashes.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );

        // 没有 primary 标记时回退第一个文件
        let mut loose = parse_versions(VERSIONS_JSON).unwrap().remove(0);
        for f in &mut loose.files {
            f.primary = false;
        }
        assert!(loose.primary_file().is_some());
    }

    #[test]
    fn version_file_task_builds_with_sha1_and_size() {
        let versions = parse_versions(VERSIONS_JSON).unwrap();
        let file = &versions[0].files[0];
        let base = Path::new("/data/instances/demo/.minecraft/mods");
        let task = file.download_task(base).unwrap();
        assert_eq!(task.tag.as_deref(), Some("modrinth"));
        assert_eq!(
            task.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(task.expected_size, Some(1024));
        assert!(task.dest.starts_with(base));
        assert!(task.dest.ends_with("sodium-0.5.3.jar"));
    }

    #[test]
    fn version_file_task_rejects_unsafe_name() {
        let file = VersionFile {
            url: "https://cdn.modrinth.com/evil.jar".to_string(),
            filename: "../evil.jar".to_string(),
            size: 1,
            hashes: FileHashes::default(),
            primary: true,
        };
        let err = file
            .download_task(Path::new("/data/instances/demo/.minecraft/mods"))
            .unwrap_err();
        assert!(err.to_string().contains("不安全"), "got: {err}");
    }

    #[test]
    fn search_request_pairs_and_defaults() {
        let req = SearchRequest::new("sodium")
            .with_project_type("mod")
            .with_limit(5)
            .with_offset(10)
            .with_index("downloads");
        let pairs = req.query_pairs();
        assert!(pairs.contains(&("limit".to_string(), "5".to_string())));
        assert!(pairs.contains(&("offset".to_string(), "10".to_string())));
        assert!(pairs.contains(&("query".to_string(), "sodium".to_string())));
        assert!(pairs
            .iter()
            .any(|(k, v)| k == "facets" && v.contains("project_type:mod")));
        assert!(pairs
            .iter()
            .any(|(k, v)| k == "index" && v == "downloads"));

        // 默认请求不带 facets / index
        let bare = SearchRequest::new("").query_pairs();
        assert!(!bare.iter().any(|(k, _)| k == "facets"));
        assert!(!bare.iter().any(|(k, _)| k == "index"));

        // 缓存键对参数顺序不敏感由 cache 模块保证，这里确认键含路径
        let key = cache::cache_key("/search", &pairs);
        assert!(key.starts_with("/search?"));
    }
}
