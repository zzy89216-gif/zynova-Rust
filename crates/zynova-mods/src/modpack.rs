// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 整合包：Modrinth `.mrpack`（zip + `modrinth.index.json`）与 CurseForge（`manifest.json`）。
//!
//! - `.mrpack`：解析索引 → 生成 [`InstallPlan`]；下载任务交给下载引擎执行，
//!   `overrides/` 目录用 [`extract_overrides`] 解包到实例 `.minecraft` 目录；
//! - CurseForge：仅完成清单解析（结构已留好，便于后续补齐），安装为
//!   **实验性声明**：当前版本返回带明确说明的错误（v1 不完整支持）。
//!
//! 所有落盘路径（索引内的 `path` 与 overrides 条目）都经过
//! `zynova_core::safe_path` 校验，拒绝 `../` 等穿越写法。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zynova_core::safe_path;
use zynova_core::{CoreError, CoreResult};
use zynova_download::{Priority, TaskSpec};

/// `.mrpack` 包内索引文件名。
pub const MODRINTH_INDEX_ENTRY: &str = "modrinth.index.json";
/// CurseForge 包内清单文件名。
pub const CURSEFORGE_MANIFEST_ENTRY: &str = "manifest.json";
/// `.mrpack` 内 overrides 目录前缀。
pub const OVERRIDES_PREFIX: &str = "overrides/";

/// 环境要求：文件在客户端 / 服务端的安装要求。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvRequirement {
    /// 必须安装。
    Required,
    /// 可选（本启动器默认不装，仅记录在 `InstallPlan::skipped`）。
    Optional,
    /// 不支持（出现即报错，不静默跳过）。
    Unsupported,
    /// 未知取值（向前兼容，按可选处理并记录）。
    #[serde(other)]
    Other,
}

/// 文件环境声明（`env`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackEnv {
    /// 客户端要求。
    pub client: EnvRequirement,
    /// 服务端要求。
    pub server: EnvRequirement,
}

/// 文件哈希（Modrinth 整合包索引通常提供 sha1 与 sha512）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackHashes {
    /// SHA-1。
    #[serde(default)]
    pub sha1: Option<String>,
    /// SHA-256。
    #[serde(default)]
    pub sha256: Option<String>,
    /// SHA-512。
    #[serde(default)]
    pub sha512: Option<String>,
}

/// `modrinth.index.json` 索引。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModrinthIndex {
    /// 索引格式版本（当前为 1）。
    pub format_version: u32,
    /// 目标游戏（应为 `minecraft`）。
    pub game: String,
    /// 整合包版本 ID。
    pub version_id: String,
    /// 整合包名。
    pub name: String,
    /// 简介（可能缺失）。
    #[serde(default)]
    pub summary: Option<String>,
    /// 依赖：`minecraft` 与 `forge` / `fabric-loader` / `quilt-loader` / `neoforge` 等。
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    /// 需下载文件。
    #[serde(default)]
    pub files: Vec<PackFile>,
}

/// 索引中的待下载文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackFile {
    /// 相对实例 `.minecraft` 目录的路径（POSIX 分隔符）。
    pub path: String,
    /// 哈希。
    #[serde(default)]
    pub hashes: PackHashes,
    /// 环境声明（缺失时按 `required` 处理）。
    #[serde(default)]
    pub env: Option<PackEnv>,
    /// 下载地址（第一个为主源，其余为候选镜像）。
    #[serde(default)]
    pub downloads: Vec<String>,
    /// 文件大小（字节）。
    #[serde(default)]
    pub file_size: u64,
}

/// 被跳过的文件（可选 / 未知环境要求），便于 UI 提示。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkippedFile {
    /// 索引内路径。
    pub path: String,
    /// 跳过原因。
    pub reason: String,
}

/// 安装计划：由本模块生成、交给上层执行。
///
/// - `downloads` 交给下载引擎（任务带 SHA-1 / 大小 / 候选源，分组标签 `modpack`）；
/// - `overrides` 是包内 `overrides/` 目录下的文件清单（相对 `.minecraft`），
///   用 [`extract_overrides`] 解包到实例目录；
/// - `dependencies` 供上层先安装加载器（forge / fabric / quilt / neoforge）。
#[derive(Debug, Clone)]
pub struct InstallPlan {
    /// 整合包名。
    pub name: String,
    /// 整合包版本 ID。
    pub version_id: String,
    /// 加载器依赖。
    pub dependencies: BTreeMap<String, String>,
    /// 实例 `.minecraft` 目录。
    pub minecraft_dir: PathBuf,
    /// 下载任务。
    pub downloads: Vec<TaskSpec>,
    /// 包内 `overrides/` 下的文件（相对 `.minecraft`）。
    pub overrides: Vec<String>,
    /// 因环境要求被跳过的文件。
    pub skipped: Vec<SkippedFile>,
}

/// 解析 `modrinth.index.json` 文本。
pub fn parse_index(text: &str) -> CoreResult<ModrinthIndex> {
    serde_json::from_str(text)
        .map_err(|e| CoreError::game(format!("modrinth.index.json 解析失败: {e}")))
}

/// 由索引生成安装计划。
///
/// - `env.client == Required`（或缺省）才生成下载任务；
/// - `env.client == Unsupported` 直接报错（客户端装不了，明确提示）；
/// - `env.client == Optional / 未知` 记入 `skipped`；
/// - `path` 必须落在 `minecraft_dir` 内（`safe_path` 校验），否则报错。
pub fn plan_from_index(index: &ModrinthIndex, minecraft_dir: &Path) -> CoreResult<InstallPlan> {
    let mut downloads = Vec::new();
    let mut skipped = Vec::new();
    for file in &index.files {
        let client_env = file
            .env
            .as_ref()
            .map_or(EnvRequirement::Required, |env| env.client);
        match client_env {
            EnvRequirement::Unsupported => {
                return Err(CoreError::game(format!(
                    "整合包文件 `{}` 声明客户端不支持（env.client = unsupported），无法安装",
                    file.path
                )));
            }
            EnvRequirement::Required => {}
            EnvRequirement::Optional | EnvRequirement::Other => {
                skipped.push(SkippedFile {
                    path: file.path.clone(),
                    reason: "客户端环境要求为可选/未知，已跳过".to_string(),
                });
                continue;
            }
        }
        let url = file.downloads.first().ok_or_else(|| {
            CoreError::game(format!("整合包文件 `{}` 没有可用下载地址", file.path))
        })?;
        let name = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .to_string();
        let dest = safe_path::ensure_within(minecraft_dir, Path::new(&file.path))
            .map_err(|e| CoreError::game(format!("整合包文件路径不安全 `{}`: {e}", file.path)))?;
        let mut task = TaskSpec::new(name, url.clone(), dest)
            .with_priority(Priority::High)
            .with_tag("modpack");
        if file.downloads.len() > 1 {
            task = task.with_sources(file.downloads.clone());
        }
        if let Some(sha1) = &file.hashes.sha1 {
            task = task.with_sha1(sha1.clone());
        }
        if file.file_size > 0 {
            task = task.with_size(file.file_size);
        }
        downloads.push(task);
    }
    Ok(InstallPlan {
        name: index.name.clone(),
        version_id: index.version_id.clone(),
        dependencies: index.dependencies.clone(),
        minecraft_dir: minecraft_dir.to_path_buf(),
        downloads,
        overrides: Vec::new(),
        skipped,
    })
}

/// 打开整合包 zip 并读取一个文本条目。
fn read_zip_entry_text(zip_path: &Path, entry: &str) -> CoreResult<String> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        CoreError::game(format!("无法读取整合包 zip `{}`: {e}", zip_path.display()))
    })?;
    let mut entry_file = archive
        .by_name(entry)
        .map_err(|e| CoreError::game(format!("整合包内缺少 `{entry}`: {e}")))?;
    let mut text = String::new();
    entry_file.read_to_string(&mut text)?;
    Ok(text)
}

/// 解析 `.mrpack` 并生成安装计划（含 `overrides/` 清单）。
pub fn plan_from_mrpack(zip_path: &Path, minecraft_dir: &Path) -> CoreResult<InstallPlan> {
    let text = read_zip_entry_text(zip_path, MODRINTH_INDEX_ENTRY)?;
    let index = parse_index(&text)?;
    let mut plan = plan_from_index(&index, minecraft_dir)?;
    plan.overrides = list_overrides(zip_path)?;
    Ok(plan)
}

/// 列出包内 `overrides/` 目录下的文件（相对 `.minecraft` 的路径，按名称排序）。
pub fn list_overrides(zip_path: &Path) -> CoreResult<Vec<String>> {
    let file = File::open(zip_path)?;
    let archive = zip::ZipArchive::new(file).map_err(|e| {
        CoreError::game(format!("无法读取整合包 zip `{}`: {e}", zip_path.display()))
    })?;
    let mut out = Vec::new();
    for name in archive.file_names() {
        if let Some(rel) = name.strip_prefix(OVERRIDES_PREFIX) {
            if !rel.is_empty() && !name.ends_with('/') {
                out.push(rel.to_string());
            }
        }
    }
    out.sort();
    Ok(out)
}

/// 校验 overrides 条目的相对路径，返回实例内的目标绝对路径。
///
/// 单独暴露以便在解包前做同规则的路径安全校验（拒绝 `../` 等穿越写法）。
pub fn override_dest(minecraft_dir: &Path, relative: &str) -> CoreResult<PathBuf> {
    safe_path::ensure_within(minecraft_dir, Path::new(relative))
        .map_err(|e| CoreError::game(format!("整合包 overrides 路径不安全 `{relative}`: {e}")))
}

/// 把 `overrides/` 目录解包到实例 `.minecraft` 目录。
///
/// 每个条目都经 [`override_dest`] 做 `safe_path` 校验；
/// 返回解包出的文件相对路径列表（按名称排序）。
pub fn extract_overrides(zip_path: &Path, minecraft_dir: &Path) -> CoreResult<Vec<String>> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        CoreError::game(format!("无法读取整合包 zip `{}`: {e}", zip_path.display()))
    })?;
    let mut extracted = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::game(format!("读取 zip 条目失败: {e}")))?;
        let name = entry.name().to_string();
        let Some(rel) = name.strip_prefix(OVERRIDES_PREFIX) else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }
        let dest = override_dest(minecraft_dir, rel)?;
        if name.ends_with('/') {
            std::fs::create_dir_all(&dest)?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        std::fs::write(&dest, &bytes)?;
        extracted.push(rel.to_string());
    }
    extracted.sort();
    Ok(extracted)
}

/// CurseForge 加载器声明。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfManifestModLoader {
    /// 形如 `forge-14.23.5.2859` / `fabric-0.14.21`。
    pub id: String,
    /// 是否主加载器。
    #[serde(default)]
    pub primary: bool,
}

/// CurseForge 清单中的 Minecraft 段。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfManifestMinecraft {
    /// 目标 Minecraft 版本。
    pub version: String,
    /// 加载器列表。
    #[serde(default)]
    pub mod_loaders: Vec<CfManifestModLoader>,
}

/// CurseForge 清单文件条目（注意：真实字段为 `projectID` / `fileID` 大写 D）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfManifestFile {
    /// 项目 ID。
    #[serde(rename = "projectID")]
    pub project_id: u64,
    /// 文件 ID。
    #[serde(rename = "fileID")]
    pub file_id: u64,
    /// 是否必需。
    #[serde(default = "default_true")]
    pub required: bool,
}

/// CurseForge 默认必需。
fn default_true() -> bool {
    true
}

/// CurseForge 整合包 `manifest.json`（实验性：结构先行，安装待后续版本实现）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfManifest {
    /// 固定为 `minecraftModpack`。
    pub manifest_type: String,
    /// 清单版本。
    pub manifest_version: u32,
    /// 整合包名。
    pub name: String,
    /// 整合包版本。
    pub version: String,
    /// 作者（可能缺失）。
    #[serde(default)]
    pub author: Option<String>,
    /// Minecraft 与加载器依赖。
    pub minecraft: CfManifestMinecraft,
    /// 文件清单。
    #[serde(default)]
    pub files: Vec<CfManifestFile>,
}

/// 解析 CurseForge `manifest.json` 文本（实验性）。
pub fn parse_curseforge_manifest(text: &str) -> CoreResult<CfManifest> {
    serde_json::from_str(text)
        .map_err(|e| CoreError::game(format!("CurseForge manifest.json 解析失败: {e}")))
}

/// 解析 CurseForge 整合包 zip 并生成安装计划。
///
/// **实验性**：当前版本仅完成清单解析（结构已留好），自动安装尚未完整支持，
/// 调用会返回带说明的错误；请在后续版本补齐前改用 Modrinth 整合包或手动安装。
pub fn plan_from_curseforge_zip(zip_path: &Path) -> CoreResult<InstallPlan> {
    let text = read_zip_entry_text(zip_path, CURSEFORGE_MANIFEST_ENTRY)?;
    let manifest = parse_curseforge_manifest(&text)?;
    Err(CoreError::game(format!(
        "CurseForge 整合包自动安装为实验性功能（v1 不完整支持）：已识别整合包 `{}`（版本 {}，Minecraft {}），\
         请在后续版本提供完整支持前改用 Modrinth 整合包或手动安装",
        manifest.name, manifest.version, manifest.minecraft.version
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX_JSON: &str = r#"{
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": "1.0.0",
        "name": "Demo Pack",
        "summary": "A demo pack",
        "dependencies": {
            "minecraft": "1.20.1",
            "fabric-loader": "0.14.21"
        },
        "files": [
            {
                "path": "mods/sodium.jar",
                "hashes": { "sha1": "aa11", "sha512": "bb22" },
                "env": { "client": "required", "server": "required" },
                "downloads": [
                    "https://cdn.modrinth.com/sodium-1.jar",
                    "https://mirror.example/sodium-1.jar"
                ],
                "fileSize": 2048
            },
            {
                "path": "config/opt.cfg",
                "hashes": { "sha1": "cc33" },
                "env": { "client": "optional", "server": "optional" },
                "downloads": ["https://cdn.modrinth.com/opt.cfg"],
                "fileSize": 32
            }
        ]
    }"#;

    const CF_MANIFEST_JSON: &str = r#"{
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "name": "Demo CF Pack",
        "version": "1.0.0",
        "author": "tester",
        "minecraft": {
            "version": "1.20.1",
            "modLoaders": [ { "id": "fabric-0.14.21", "primary": true } ]
        },
        "files": [ { "projectID": 306612, "fileID": 4456789, "required": true } ]
    }"#;

    /// 生成测试用临时目录（按标签 + 进程 + 毫秒区分，避免互相干扰）。
    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zynova-mods-{label}-{}-{}",
            std::process::id(),
            zynova_core::util::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 在磁盘上造一个 zip：`None` 表示目录条目。
    fn make_zip_file(path: &Path, entries: &[(&str, Option<&[u8]>)]) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            match data {
                Some(bytes) => {
                    writer.start_file(*name, options).unwrap();
                    std::io::Write::write_all(&mut writer, bytes).unwrap();
                }
                None => {
                    writer.add_directory(*name, options).unwrap();
                }
            }
        }
        writer.finish().unwrap();
    }

    #[test]
    fn parse_index_fixture() {
        let index = parse_index(INDEX_JSON).unwrap();
        assert_eq!(index.format_version, 1);
        assert_eq!(index.name, "Demo Pack");
        assert_eq!(
            index.dependencies.get("minecraft").map(String::as_str),
            Some("1.20.1")
        );
        assert_eq!(
            index.dependencies.get("fabric-loader").map(String::as_str),
            Some("0.14.21")
        );
        assert_eq!(index.files.len(), 2);
        assert_eq!(index.files[0].downloads.len(), 2);
    }

    #[test]
    fn plan_filters_env_and_builds_tasks() {
        let index = parse_index(INDEX_JSON).unwrap();
        let dir = Path::new("/data/instances/demo/.minecraft");
        let plan = plan_from_index(&index, dir).unwrap();
        // 只有 required 的文件生成下载任务，optional 进入 skipped
        assert_eq!(plan.downloads.len(), 1);
        assert_eq!(plan.skipped.len(), 1);
        assert_eq!(plan.skipped[0].path, "config/opt.cfg");

        let task = &plan.downloads[0];
        assert_eq!(task.name, "sodium.jar");
        assert_eq!(task.sha1.as_deref(), Some("aa11"));
        assert_eq!(task.expected_size, Some(2048));
        assert_eq!(task.tag.as_deref(), Some("modpack"));
        assert_eq!(task.sources.len(), 2); // 主源 + 镜像
        assert!(task.dest.starts_with(dir));
        assert!(task.dest.ends_with("mods/sodium.jar"));
        assert_eq!(plan.dependencies.len(), 2);
    }

    #[test]
    fn plan_errors_on_unsupported_client_env() {
        let mut index = parse_index(INDEX_JSON).unwrap();
        index.files[0].env = Some(PackEnv {
            client: EnvRequirement::Unsupported,
            server: EnvRequirement::Required,
        });
        let err =
            plan_from_index(&index, Path::new("/data/instances/demo/.minecraft")).unwrap_err();
        assert!(err.to_string().contains("unsupported"), "got: {err}");
    }

    #[test]
    fn plan_rejects_path_traversal() {
        let mut index = parse_index(INDEX_JSON).unwrap();
        index.files[1].path = "../evil.jar".to_string();
        index.files[1].env = Some(PackEnv {
            client: EnvRequirement::Required,
            server: EnvRequirement::Required,
        });
        let err =
            plan_from_index(&index, Path::new("/data/instances/demo/.minecraft")).unwrap_err();
        assert!(err.to_string().contains("不安全"), "got: {err}");
    }

    #[test]
    fn plan_rejects_file_without_download_url() {
        let mut index = parse_index(INDEX_JSON).unwrap();
        index.files[1].env = Some(PackEnv {
            client: EnvRequirement::Required,
            server: EnvRequirement::Required,
        });
        index.files[1].downloads.clear();
        let err =
            plan_from_index(&index, Path::new("/data/instances/demo/.minecraft")).unwrap_err();
        assert!(err.to_string().contains("下载地址"), "got: {err}");
    }

    #[test]
    fn mrpack_plan_and_overrides_roundtrip() {
        let dir = temp_dir("mrpack");
        let zip_path = dir.join("pack.mrpack");
        let options_txt: &[u8] = b"renderDistance=12\n";
        make_zip_file(
            &zip_path,
            &[
                ("modrinth.index.json", Some(INDEX_JSON.as_bytes())),
                ("overrides/", None),
                ("overrides/config/options.txt", Some(options_txt)),
                ("overrides/mods/inner.jar", Some(b"fake jar".as_slice())),
            ],
        );
        let mc_dir = dir.join(".minecraft");
        let plan = plan_from_mrpack(&zip_path, &mc_dir).unwrap();
        assert_eq!(plan.name, "Demo Pack");
        assert_eq!(plan.overrides.len(), 2);
        assert!(plan.overrides.contains(&"config/options.txt".to_string()));
        assert!(plan.overrides.contains(&"mods/inner.jar".to_string()));

        let extracted = extract_overrides(&zip_path, &mc_dir).unwrap();
        assert_eq!(extracted.len(), 2);
        assert!(mc_dir.join("config/options.txt").is_file());
        assert_eq!(
            std::fs::read_to_string(mc_dir.join("config/options.txt")).unwrap(),
            "renderDistance=12\n"
        );
        assert!(mc_dir.join("mods/inner.jar").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn override_dest_rejects_traversal() {
        let mc_dir = Path::new("/data/instances/demo/.minecraft");
        let ok = override_dest(mc_dir, "config/options.txt").unwrap();
        assert_eq!(
            ok,
            Path::new("/data/instances/demo/.minecraft/config/options.txt")
        );
        let err = override_dest(mc_dir, "../evil.txt").unwrap_err();
        assert!(err.to_string().contains("不安全"), "got: {err}");
        let err = override_dest(mc_dir, "mods/../../escape.txt").unwrap_err();
        assert!(err.to_string().contains("不安全"), "got: {err}");
    }

    #[test]
    fn curseforge_manifest_reports_experimental() {
        // 清单本身可以解析（结构留好）
        let manifest = parse_curseforge_manifest(CF_MANIFEST_JSON).unwrap();
        assert_eq!(manifest.name, "Demo CF Pack");
        assert_eq!(manifest.files[0].project_id, 306612);
        assert!(manifest.files[0].required);

        // 但生成安装计划会明确报错（v1 不完整支持）
        let dir = temp_dir("cfpack");
        let zip_path = dir.join("pack.zip");
        make_zip_file(
            &zip_path,
            &[("manifest.json", Some(CF_MANIFEST_JSON.as_bytes()))],
        );
        let err = plan_from_curseforge_zip(&zip_path).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("实验"), "got: {msg}");
        assert!(msg.contains("Demo CF Pack"), "got: {msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
