// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 本地模组 jar：识别（`fabric.mod.json` / `quilt.mod.json` / `META-INF/mods.toml`）、
//! mods 目录列表、启用 / 禁用（改名 `.disabled`）、删除。
//!
//! 目录约定：`instance_dir` 指实例的 `.minecraft` 目录，模组在其 [`MODS_DIR`] 子目录。
//! 所有文件操作都经过 `zynova_core::safe_path` 校验。

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use zynova_core::safe_path;
use zynova_core::{CoreError, CoreResult};

/// 实例内模组目录名。
pub const MODS_DIR: &str = "mods";
/// 禁用后缀（追加在完整文件名后）。
pub const DISABLED_SUFFIX: &str = ".disabled";

/// 模组加载器。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ModLoader {
    /// Fabric。
    Fabric,
    /// Quilt。
    Quilt,
    /// Forge。
    Forge,
    /// 无法识别。
    Unknown,
}

impl std::fmt::Display for ModLoader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            ModLoader::Fabric => "fabric",
            ModLoader::Quilt => "quilt",
            ModLoader::Forge => "forge",
            ModLoader::Unknown => "unknown",
        };
        f.write_str(s)
    }
}

/// 模组元数据（从 jar 内清单读取）。
#[derive(Debug, Clone, Serialize)]
pub struct ModMeta {
    /// 模组 ID。
    pub id: String,
    /// 显示名（缺失时回退为 ID）。
    pub name: String,
    /// 版本（缺失时为空串）。
    pub version: String,
    /// 加载器。
    pub loader: ModLoader,
}

/// 本地模组文件条目。
#[derive(Debug, Clone, Serialize)]
pub struct LocalMod {
    /// 文件名（含 `.disabled` 后缀）。
    pub file_name: String,
    /// 完整路径。
    pub path: PathBuf,
    /// 文件大小（字节）。
    pub size_bytes: u64,
    /// 最后修改时间。
    pub modified: DateTime<Utc>,
    /// 是否已禁用（`.disabled` 后缀）。
    pub disabled: bool,
    /// jar 内识别出的元数据（无法识别或已禁用时为 `None`）。
    pub meta: Option<ModMeta>,
}

/// 识别 jar 内的模组清单。
///
/// 依次检查 `fabric.mod.json`、`quilt.mod.json`、`META-INF/mods.toml`（同时存在时
/// 前者优先）；三者都没有时返回 `Ok(None)`（不是可识别的模组，例如纯库 jar）。
pub fn identify_jar(path: &Path) -> CoreResult<Option<ModMeta>> {
    let file = File::open(path)
        .map_err(|e| CoreError::game(format!("无法打开 jar `{}`: {e}", path.display())))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| CoreError::game(format!("无法读取 zip `{}`: {e}", path.display())))?;

    if let Ok(mut entry) = archive.by_name("fabric.mod.json") {
        let mut text = String::new();
        entry.read_to_string(&mut text)?;
        let manifest: FabricManifest = serde_json::from_str(&text)
            .map_err(|e| CoreError::game(format!("fabric.mod.json 解析失败: {e}")))?;
        let id = manifest
            .id
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CoreError::game("fabric.mod.json 缺少 id"))?;
        return Ok(Some(ModMeta {
            name: manifest.name.unwrap_or_else(|| id.clone()),
            version: manifest.version.unwrap_or_default(),
            id,
            loader: ModLoader::Fabric,
        }));
    }

    if let Ok(mut entry) = archive.by_name("quilt.mod.json") {
        let mut text = String::new();
        entry.read_to_string(&mut text)?;
        let manifest: QuiltManifest = serde_json::from_str(&text)
            .map_err(|e| CoreError::game(format!("quilt.mod.json 解析失败: {e}")))?;
        let loader = manifest
            .quilt_loader
            .ok_or_else(|| CoreError::game("quilt.mod.json 缺少 quilt_loader"))?;
        let id = loader
            .id
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CoreError::game("quilt.mod.json 缺少 quilt_loader.id"))?;
        return Ok(Some(ModMeta {
            name: loader
                .metadata
                .and_then(|m| m.name)
                .unwrap_or_else(|| id.clone()),
            version: loader.version.unwrap_or_default(),
            id,
            loader: ModLoader::Quilt,
        }));
    }

    if let Ok(mut entry) = archive.by_name("META-INF/mods.toml") {
        let mut text = String::new();
        entry.read_to_string(&mut text)?;
        return Ok(Some(parse_mods_toml(&text)?));
    }

    Ok(None)
}

/// 解析 Forge `META-INF/mods.toml`（取第一个 `[[mods]]` 条目）。
fn parse_mods_toml(text: &str) -> CoreResult<ModMeta> {
    let value: toml::Value =
        toml::from_str(text).map_err(|e| CoreError::game(format!("mods.toml 解析失败: {e}")))?;
    let mods = value
        .get("mods")
        .and_then(|v| v.as_array())
        .ok_or_else(|| CoreError::game("mods.toml 缺少 [[mods]] 段"))?;
    let first = mods
        .first()
        .ok_or_else(|| CoreError::game("mods.toml 的 [[mods]] 段为空"))?;
    let id = first
        .get("modId")
        .and_then(toml_string)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CoreError::game("mods.toml 缺少 modId"))?;
    Ok(ModMeta {
        name: first
            .get("displayName")
            .and_then(toml_string)
            .unwrap_or_else(|| id.clone()),
        version: first
            .get("version")
            .and_then(toml_string)
            .unwrap_or_default(),
        id,
        loader: ModLoader::Forge,
    })
}

/// 把 TOML 标量转成字符串（`version = 5` 这类非字符串字面量也能读出）。
fn toml_string(value: &toml::Value) -> Option<String> {
    match value {
        toml::Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// 列出实例 mods 目录下的 jar（启用 + 禁用），按修改时间从新到旧排序。
///
/// 目录不存在视为空列表（全新实例）。
pub fn list_mods(instance_dir: &Path) -> CoreResult<Vec<LocalMod>> {
    let mods_dir = instance_dir.join(MODS_DIR);
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&mods_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !(file_name.ends_with(".jar") || file_name.ends_with(".jar.disabled")) {
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let metadata = std::fs::metadata(&path)?;
        let modified = DateTime::<Utc>::from(metadata.modified()?);
        let disabled = file_name.ends_with(DISABLED_SUFFIX);
        // 已禁用的 jar 不再解析清单（节省开销）；单个 jar 识别失败不影响整体列表
        let meta = if disabled {
            None
        } else {
            identify_jar(&path).ok().flatten()
        };
        out.push(LocalMod {
            file_name,
            path,
            size_bytes: metadata.len(),
            modified,
            disabled,
            meta,
        });
    }
    out.sort_by_key(|item| std::cmp::Reverse(item.modified));
    Ok(out)
}

/// 启用 / 禁用模组（改名追加 / 去掉 `.disabled` 后缀）。
///
/// `file_name` 是 mods 目录内的文件名（可处于任意状态）；返回改名后的实际路径。
/// 已处于目标状态时幂等返回；目标文件不存在时报错。
pub fn set_mod_enabled(instance_dir: &Path, file_name: &str, enabled: bool) -> CoreResult<PathBuf> {
    let mods_dir = instance_dir.join(MODS_DIR);
    let current = safe_path::ensure_within(&mods_dir, Path::new(file_name))
        .map_err(|e| CoreError::game(format!("模组文件名不安全 `{file_name}`: {e}")))?;
    let base_name = file_name.strip_suffix(DISABLED_SUFFIX).unwrap_or(file_name);
    let target_name = if enabled {
        base_name.to_string()
    } else if file_name.ends_with(DISABLED_SUFFIX) {
        file_name.to_string()
    } else {
        format!("{file_name}{DISABLED_SUFFIX}")
    };
    let target = safe_path::ensure_within(&mods_dir, Path::new(&target_name))
        .map_err(|e| CoreError::game(format!("模组文件名不安全 `{target_name}`: {e}")))?;

    if current == target {
        return if current.exists() {
            Ok(target)
        } else {
            Err(CoreError::game(format!("mods 目录中不存在 `{file_name}`")))
        };
    }
    if !current.exists() {
        return Err(CoreError::game(format!("mods 目录中不存在 `{file_name}`")));
    }
    std::fs::rename(&current, &target)?;
    Ok(target)
}

/// 删除模组文件（启用或禁用状态均可），路径过 `safe_path` 校验。
pub fn delete_mod(instance_dir: &Path, file_name: &str) -> CoreResult<()> {
    let mods_dir = instance_dir.join(MODS_DIR);
    let target = safe_path::ensure_within(&mods_dir, Path::new(file_name))
        .map_err(|e| CoreError::game(format!("模组文件名不安全 `{file_name}`: {e}")))?;
    if !target.exists() {
        return Err(CoreError::game(format!("mods 目录中不存在 `{file_name}`")));
    }
    std::fs::remove_file(target)?;
    Ok(())
}

/// fabric.mod.json 清单。
#[derive(Deserialize)]
struct FabricManifest {
    /// 模组 ID。
    #[serde(default)]
    id: Option<String>,
    /// 模组版本。
    #[serde(default)]
    version: Option<String>,
    /// 显示名。
    #[serde(default)]
    name: Option<String>,
}

/// quilt.mod.json 清单。
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
struct QuiltManifest {
    /// 加载器描述。
    #[serde(default)]
    quilt_loader: Option<QuiltLoader>,
}

/// quilt_loader 段。
#[derive(Deserialize)]
struct QuiltLoader {
    /// 模组 ID。
    #[serde(default)]
    id: Option<String>,
    /// 模组版本。
    #[serde(default)]
    version: Option<String>,
    /// 元数据（含显示名）。
    #[serde(default)]
    metadata: Option<QuiltMetadata>,
}

/// quilt_loader.metadata 段。
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
struct QuiltMetadata {
    /// 显示名。
    #[serde(default)]
    name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const FABRIC_JSON: &str =
        r#"{"schemaVersion":1,"id":"sodium","version":"0.5.3","name":"Sodium","depends":{}}"#;
    const QUILT_JSON: &str = r#"{"schema_version":1,"quilt_loader":{"id":"qsl","version":"6.1.0","metadata":{"name":"Quilted Fabric API"}}}"#;
    const MODS_TOML: &str = r#"
modLoader="javafml"
loaderVersion="[40,)"
license="MIT"

[[mods]]
modId="examplemod"
version=5
displayName="Example Mod"
"#;

    /// 生成测试用临时目录。
    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zynova-mods-{label}-{}-{}",
            std::process::id(),
            zynova_core::util::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 在内存里造一个“jar”（zip）的字节流。
    fn make_jar_bytes(entries: &[(&str, &str)]) -> Vec<u8> {
        let cursor = std::io::Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(cursor);
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            std::io::Write::write_all(&mut writer, data.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn identify_fabric_jar() {
        let dir = temp_dir("fabric");
        let jar = dir.join("sodium.jar");
        std::fs::write(&jar, make_jar_bytes(&[("fabric.mod.json", FABRIC_JSON)])).unwrap();
        let meta = identify_jar(&jar).unwrap().unwrap();
        assert_eq!(meta.loader, ModLoader::Fabric);
        assert_eq!(meta.id, "sodium");
        assert_eq!(meta.version, "0.5.3");
        assert_eq!(meta.name, "Sodium");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identify_quilt_jar() {
        let dir = temp_dir("quilt");
        let jar = dir.join("qsl.jar");
        std::fs::write(&jar, make_jar_bytes(&[("quilt.mod.json", QUILT_JSON)])).unwrap();
        let meta = identify_jar(&jar).unwrap().unwrap();
        assert_eq!(meta.loader, ModLoader::Quilt);
        assert_eq!(meta.id, "qsl");
        assert_eq!(meta.version, "6.1.0");
        assert_eq!(meta.name, "Quilted Fabric API");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identify_forge_jar_with_numeric_version() {
        let dir = temp_dir("forge");
        let jar = dir.join("example.jar");
        std::fs::write(&jar, make_jar_bytes(&[("META-INF/mods.toml", MODS_TOML)])).unwrap();
        let meta = identify_jar(&jar).unwrap().unwrap();
        assert_eq!(meta.loader, ModLoader::Forge);
        assert_eq!(meta.id, "examplemod");
        // TOML 里写成数字的 version 也能读出
        assert_eq!(meta.version, "5");
        assert_eq!(meta.name, "Example Mod");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identify_plain_zip_returns_none() {
        let dir = temp_dir("plain");
        let jar = dir.join("lib.jar");
        std::fs::write(&jar, make_jar_bytes(&[("README.txt", "not a mod")])).unwrap();
        assert!(identify_jar(&jar).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identify_broken_zip_is_error() {
        let dir = temp_dir("broken");
        let jar = dir.join("bad.jar");
        std::fs::write(&jar, b"this is not a zip file").unwrap();
        assert!(identify_jar(&jar).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_mods_sorts_by_mtime_and_marks_disabled() {
        let dir = temp_dir("list");
        let mods_dir = dir.join(MODS_DIR);
        std::fs::create_dir_all(&mods_dir).unwrap();
        let b = mods_dir.join("b.jar");
        std::fs::write(&b, make_jar_bytes(&[("fabric.mod.json", FABRIC_JSON)])).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let a = mods_dir.join("a.jar");
        std::fs::write(&a, make_jar_bytes(&[("fabric.mod.json", FABRIC_JSON)])).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        // 禁用的 jar 内容故意不是 zip：不应触发解析
        let disabled = mods_dir.join("c.jar.disabled");
        std::fs::write(&disabled, b"old jar bytes").unwrap();

        let mods = list_mods(&dir).unwrap();
        assert_eq!(mods.len(), 3);
        // 按修改时间从新到旧：c 最后写入、b 最早
        assert_eq!(mods[0].file_name, "c.jar.disabled");
        assert_eq!(mods[1].file_name, "a.jar");
        assert_eq!(mods[2].file_name, "b.jar");
        let disabled_mod = &mods[0];
        assert!(disabled_mod.disabled);
        assert!(disabled_mod.meta.is_none());
        let enabled = mods.iter().find(|m| m.file_name == "a.jar").unwrap();
        assert!(enabled.meta.is_some());
        assert_eq!(enabled.meta.as_ref().unwrap().id, "sodium");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_mods_empty_when_dir_missing() {
        let dir = temp_dir("empty");
        assert!(list_mods(&dir).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enable_disable_and_delete_roundtrip() {
        let dir = temp_dir("toggle");
        let mods_dir = dir.join(MODS_DIR);
        std::fs::create_dir_all(&mods_dir).unwrap();
        std::fs::write(mods_dir.join("a.jar"), b"jar bytes").unwrap();

        // 禁用
        let target = set_mod_enabled(&dir, "a.jar", false).unwrap();
        assert!(target.ends_with("a.jar.disabled"));
        assert!(!mods_dir.join("a.jar").exists());
        assert!(mods_dir.join("a.jar.disabled").is_file());

        // 启用（传入的是禁用名）
        let back = set_mod_enabled(&dir, "a.jar.disabled", true).unwrap();
        assert!(back.ends_with("a.jar"));
        assert!(mods_dir.join("a.jar").is_file());

        // 幂等：已启用时再次启用不报错
        let again = set_mod_enabled(&dir, "a.jar", true).unwrap();
        assert!(again.ends_with("a.jar"));

        // 删除
        delete_mod(&dir, "a.jar").unwrap();
        assert!(!mods_dir.join("a.jar").exists());
        assert!(delete_mod(&dir, "a.jar").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsafe_and_missing_paths_rejected() {
        let dir = temp_dir("unsafe");
        std::fs::create_dir_all(dir.join(MODS_DIR)).unwrap();
        assert!(set_mod_enabled(&dir, "../escape.jar", false).is_err());
        assert!(delete_mod(&dir, "../escape.jar").is_err());
        assert!(delete_mod(&dir, "missing.jar").is_err());
        assert!(set_mod_enabled(&dir, "missing.jar", true).is_err());
        // 未能穿越写出文件
        assert!(!dir.join("escape.jar").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
