// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 资源包与光影包：`pack.mcmeta` 解析、实例目录扫描、删除。
//!
//! 目录约定：`instance_dir` 指实例的 `.minecraft` 目录；
//! 资源包在 [`RESOURCEPACKS_DIR`]（`.zip` 或含 `pack.mcmeta` 的子目录），
//! 光影包在 [`SHADERPACKS_DIR`]（`.zip`）。
//!
//! 删除操作只允许触碰这两个目录内的内容，并经过
//! `zynova_core::safe_path` 校验。

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;
use zynova_core::safe_path;
use zynova_core::{CoreError, CoreResult};

/// 实例内资源包目录名。
pub const RESOURCEPACKS_DIR: &str = "resourcepacks";
/// 实例内光影包目录名。
pub const SHADERPACKS_DIR: &str = "shaderpacks";
/// 允许删除操作触碰的子目录（防误删实例内其它内容）。
const DELETABLE_DIRS: [&str; 2] = [RESOURCEPACKS_DIR, SHADERPACKS_DIR];

/// `pack.mcmeta` 的 `pack` 段。
#[derive(Debug, Clone, Serialize)]
pub struct PackMeta {
    /// 资源包描述（JSON 文本组件已拍平为纯文本）。
    pub description: String,
    /// 资源包格式号。
    pub pack_format: i64,
}

/// 把 JSON 文本组件拍平为纯文本。
///
/// `description` 可能是纯字符串、`{"text": ...}` 对象或组件数组；
/// 无法识别的结构回退为其 JSON 文本（不丢信息）。
fn flatten_text_component(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(items) => items.iter().map(flatten_text_component).collect(),
        serde_json::Value::Object(map) => match map.get("text") {
            Some(text) => flatten_text_component(text),
            None => serde_json::to_string(value).unwrap_or_default(),
        },
        _ => String::new(),
    }
}

/// 解析 `pack.mcmeta` 文本。
///
/// `pack_format` 支持整数与浮点（浮点四舍五入取整）；`description` 缺失时为空串。
pub fn parse_pack_mcmeta(text: &str) -> CoreResult<PackMeta> {
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| CoreError::game(format!("pack.mcmeta 解析失败: {e}")))?;
    let pack = value
        .get("pack")
        .ok_or_else(|| CoreError::game("pack.mcmeta 缺少 pack 段"))?;
    let pack_format = match pack.get("pack_format") {
        Some(serde_json::Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.round() as i64))
            .ok_or_else(|| CoreError::game("pack.mcmeta 的 pack_format 不是有效数字"))?,
        _ => return Err(CoreError::game("pack.mcmeta 缺少 pack_format")),
    };
    let description = pack
        .get("description")
        .map(flatten_text_component)
        .unwrap_or_default();
    Ok(PackMeta {
        description,
        pack_format,
    })
}

/// 资源包条目。
#[derive(Debug, Clone, Serialize)]
pub struct ResourcePack {
    /// 显示名（zip 文件名去扩展名，或目录名）。
    pub name: String,
    /// 完整路径。
    pub path: PathBuf,
    /// 是否为目录形式（未打包）。
    pub is_directory: bool,
    /// 描述（`pack.mcmeta` 读取失败时为空串）。
    pub description: String,
    /// 资源包格式号（读取失败时为 `None`）。
    pub pack_format: Option<i64>,
    /// 文件大小（字节；目录形式为 0）。
    pub size_bytes: u64,
}

/// 读取 zip 内的 `pack.mcmeta`（任何一步失败都返回 `None`，列表保持可用）。
fn read_zip_pack_mcmeta(zip_path: &Path) -> Option<PackMeta> {
    let file = File::open(zip_path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut entry = archive.by_name("pack.mcmeta").ok()?;
    let mut text = String::new();
    entry.read_to_string(&mut text).ok()?;
    parse_pack_mcmeta(&text).ok()
}

/// 读取目录形式资源包的 `pack.mcmeta`。
fn read_dir_pack_mcmeta(dir: &Path) -> Option<PackMeta> {
    let text = std::fs::read_to_string(dir.join("pack.mcmeta")).ok()?;
    parse_pack_mcmeta(&text).ok()
}

/// 扫描实例资源包目录（`.zip` 与子目录两种形式），按名称排序。
///
/// 目录不存在视为空列表；单个条目的 `pack.mcmeta` 损坏不影响整体列表。
pub fn list_resource_packs(instance_dir: &Path) -> CoreResult<Vec<ResourcePack>> {
    let dir = instance_dir.join(RESOURCEPACKS_DIR);
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            let meta = read_dir_pack_mcmeta(&path);
            out.push(ResourcePack {
                name: file_name,
                path,
                is_directory: true,
                description: meta
                    .as_ref()
                    .map(|m| m.description.clone())
                    .unwrap_or_default(),
                pack_format: meta.map(|m| m.pack_format),
                size_bytes: 0,
            });
        } else if file_name.ends_with(".zip") {
            let meta = read_zip_pack_mcmeta(&path);
            let size_bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
            out.push(ResourcePack {
                name: file_name.trim_end_matches(".zip").to_string(),
                path,
                is_directory: false,
                description: meta
                    .as_ref()
                    .map(|m| m.description.clone())
                    .unwrap_or_default(),
                pack_format: meta.map(|m| m.pack_format),
                size_bytes,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// 光影包条目（`.zip`）。
#[derive(Debug, Clone, Serialize)]
pub struct ShaderPack {
    /// 显示名（文件名去 `.zip`）。
    pub name: String,
    /// 完整路径。
    pub path: PathBuf,
    /// 文件大小（字节）。
    pub size_bytes: u64,
}

/// 扫描实例光影包目录（`shaderpacks/*.zip`），按名称排序。
///
/// 目录不存在视为空列表。
pub fn list_shader_packs(instance_dir: &Path) -> CoreResult<Vec<ShaderPack>> {
    let dir = instance_dir.join(SHADERPACKS_DIR);
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !file_name.ends_with(".zip") || !path.is_file() {
            continue;
        }
        let size_bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
        out.push(ShaderPack {
            name: file_name.trim_end_matches(".zip").to_string(),
            path,
            size_bytes,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// 删除资源包 / 光影包。
///
/// `relative` 相对实例目录；先做词法归一化（消除 `..`），归一化后的路径必须
/// 位于 `resourcepacks/` 或 `shaderpacks/` 内，再过 `safe_path` 校验
/// （目录白名单 + 路径安全双重防护）；目录形式递归删除。
pub fn delete_pack(instance_dir: &Path, relative: &str) -> CoreResult<()> {
    // 先归一化再检查白名单，防止 `resourcepacks/../mods/x.jar` 这类绕过
    let normalized = safe_path::normalize(Path::new(relative));
    let normalized_str = normalized.to_string_lossy().into_owned();
    let allowed = DELETABLE_DIRS
        .iter()
        .any(|d| normalized_str.starts_with(&format!("{d}/")));
    if !allowed {
        return Err(CoreError::game(format!(
            "拒绝删除：路径必须位于 resourcepacks/ 或 shaderpacks/ 内（收到 `{relative}`）"
        )));
    }
    let target = safe_path::ensure_within(instance_dir, &normalized)
        .map_err(|e| CoreError::game(format!("路径不安全 `{relative}`: {e}")))?;
    if target.is_dir() {
        std::fs::remove_dir_all(target)?;
    } else if target.exists() {
        std::fs::remove_file(target)?;
    } else {
        return Err(CoreError::game(format!(
            "要删除的资源包不存在：`{relative}`"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MCMETA_SIMPLE: &str = r#"{"pack":{"pack_format":15,"description":"My pack"}}"#;
    const MCMETA_COMPONENT: &str = r#"{"pack":{"pack_format":15,"description":[{"text":"Hello "},{"text":"World","color":"red"}]}}"#;
    const MCMETA_OBJECT: &str = r#"{"pack":{"pack_format":8,"description":{"text":"Tinted"}}}"#;
    const MCMETA_FLOAT_FORMAT: &str = r#"{"pack":{"pack_format":8.0,"description":"x"}}"#;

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

    /// 在内存里造一个 zip 的字节流。
    fn make_zip_bytes(entries: &[(&str, &str)]) -> Vec<u8> {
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
    fn parse_simple_mcmeta() {
        let meta = parse_pack_mcmeta(MCMETA_SIMPLE).unwrap();
        assert_eq!(meta.description, "My pack");
        assert_eq!(meta.pack_format, 15);
    }

    #[test]
    fn parse_component_descriptions() {
        // 组件数组拼接
        let meta = parse_pack_mcmeta(MCMETA_COMPONENT).unwrap();
        assert_eq!(meta.description, "Hello World");
        // 对象形式
        let meta = parse_pack_mcmeta(MCMETA_OBJECT).unwrap();
        assert_eq!(meta.description, "Tinted");
    }

    #[test]
    fn parse_float_pack_format() {
        let meta = parse_pack_mcmeta(MCMETA_FLOAT_FORMAT).unwrap();
        assert_eq!(meta.pack_format, 8);
    }

    #[test]
    fn invalid_mcmeta_reports_clear_errors() {
        assert!(parse_pack_mcmeta("not json").is_err());
        // 缺 pack 段
        assert!(parse_pack_mcmeta(r#"{"nope":1}"#).is_err());
        // 缺 pack_format
        assert!(parse_pack_mcmeta(r#"{"pack":{"description":"x"}}"#).is_err());
        // pack_format 非数字
        assert!(parse_pack_mcmeta(r#"{"pack":{"pack_format":"15"}}"#).is_err());
    }

    #[test]
    fn list_and_delete_packs() {
        let dir = temp_dir("packs");
        let rp = dir.join(RESOURCEPACKS_DIR);
        let sp = dir.join(SHADERPACKS_DIR);
        std::fs::create_dir_all(&rp).unwrap();
        std::fs::create_dir_all(&sp).unwrap();

        // zip 形式资源包
        std::fs::write(
            rp.join("b.zip"),
            make_zip_bytes(&[("pack.mcmeta", MCMETA_COMPONENT)]),
        )
        .unwrap();
        // 目录形式资源包
        let a_dir = rp.join("a_dir");
        std::fs::create_dir_all(&a_dir).unwrap();
        std::fs::write(a_dir.join("pack.mcmeta"), MCMETA_SIMPLE).unwrap();
        // 无关文件应被忽略
        std::fs::write(rp.join("notes.txt"), "hello").unwrap();
        // 光影包
        std::fs::write(sp.join("s.zip"), b"shader zip bytes").unwrap();

        let packs = list_resource_packs(&dir).unwrap();
        assert_eq!(packs.len(), 2);
        assert_eq!(packs[0].name, "a_dir"); // 按名称排序
        assert!(packs[0].is_directory);
        assert_eq!(packs[0].description, "My pack");
        assert_eq!(packs[0].pack_format, Some(15));
        assert_eq!(packs[1].name, "b");
        assert!(!packs[1].is_directory);
        assert_eq!(packs[1].description, "Hello World");
        assert_eq!(packs[1].pack_format, Some(15));

        let shaders = list_shader_packs(&dir).unwrap();
        assert_eq!(shaders.len(), 1);
        assert_eq!(shaders[0].name, "s");
        assert_eq!(shaders[0].size_bytes, "shader zip bytes".len() as u64);

        // 删除 zip 形式
        delete_pack(&dir, "resourcepacks/b.zip").unwrap();
        assert!(!rp.join("b.zip").exists());
        // 删除目录形式
        delete_pack(&dir, "shaderpacks/s.zip").unwrap();
        assert!(!sp.join("s.zip").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listing_empty_when_dirs_missing() {
        let dir = temp_dir("packs-empty");
        assert!(list_resource_packs(&dir).unwrap().is_empty());
        assert!(list_shader_packs(&dir).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_pack_refuses_outside_scope() {
        let dir = temp_dir("packs-scope");
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::write(dir.join("mods").join("x.jar"), b"jar").unwrap();
        // 不在白名单目录内
        assert!(delete_pack(&dir, "mods/x.jar").is_err());
        // 穿越
        assert!(delete_pack(&dir, "../escape.zip").is_err());
        assert!(delete_pack(&dir, "resourcepacks/../mods/x.jar").is_err());
        // 内容未被误删
        assert!(dir.join("mods").join("x.jar").exists());
        // 不存在时报错
        assert!(delete_pack(&dir, "resourcepacks/ghost.zip").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
