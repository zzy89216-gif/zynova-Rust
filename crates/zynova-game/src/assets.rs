// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 资产（assets）索引解析与资产下载任务生成。
//!
//! 索引格式：`{"objects": {"<逻辑路径>": {"hash": "<sha1>", "size": 123}}}`。
//! 官方下载前缀为 <https://resources.download.minecraft.net/<前2位>/<hash>>，
//! 启用 BMCLAPI 时重写为镜像前缀。落盘路径固定为
//! `<assets>/objects/<前2位>/<hash>`。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zynova_core::{CoreError, CoreResult};
use zynova_download::{Priority, TaskSpec};

use crate::manifest;
use crate::version_json::AssetIndexInfo;

/// 官方资产下载前缀。
pub const ASSETS_BASE: &str = "https://resources.download.minecraft.net";

/// BMCLAPI 资产镜像前缀。
pub const ASSETS_MIRROR: &str = "https://bmclapi2.bangbang93.com/assets";

/// 资产索引里的单个对象。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetObject {
    /// 对象 SHA-1。
    pub hash: String,
    /// 对象大小（字节）。
    pub size: u64,
}

/// 资产索引 JSON（宽容模式：未知字段忽略）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AssetIndex {
    /// 逻辑路径 → 对象。
    pub objects: BTreeMap<String, AssetObject>,
}

/// 归一化并校验资产哈希（小写十六进制，长度 ≥ 2）。
fn normalize_hash(hash: &str) -> CoreResult<String> {
    let hash = hash.trim().to_ascii_lowercase();
    if hash.len() < 2 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(CoreError::game(format!("非法的资产哈希: {hash}")));
    }
    Ok(hash)
}

/// 解析资产索引 JSON。
pub fn parse_asset_index(text: &str) -> CoreResult<AssetIndex> {
    serde_json::from_str(text).map_err(|e| CoreError::game(format!("资产索引解析失败: {e}")))
}

/// 资产对象的落盘相对路径：`objects/<前2位>/<hash>`。
pub fn asset_object_path(hash: &str) -> CoreResult<PathBuf> {
    let hash = normalize_hash(hash)?;
    Ok(PathBuf::from("objects").join(&hash[..2]).join(&hash))
}

/// 资产对象的下载地址（按需走 BMCLAPI 镜像）。
pub fn asset_url(hash: &str, use_mirror: bool) -> CoreResult<String> {
    let hash = normalize_hash(hash)?;
    let base = if use_mirror {
        ASSETS_MIRROR
    } else {
        ASSETS_BASE
    };
    Ok(format!("{base}/{}/{}", &hash[..2], hash))
}

/// 为索引内全部对象生成下载任务。
///
/// 同一哈希去重（多个逻辑路径共享同一对象）；任务名携带首个逻辑路径，
/// 便于排查。地址按需走 BMCLAPI 镜像。
pub fn asset_tasks(
    index: &AssetIndex,
    assets_dir: &Path,
    use_mirror: bool,
) -> CoreResult<Vec<TaskSpec>> {
    let mut seen = BTreeSet::new();
    let mut tasks = Vec::new();
    for (logical_path, obj) in &index.objects {
        if !seen.insert(obj.hash.clone()) {
            continue;
        }
        let dest = assets_dir.join(asset_object_path(&obj.hash)?);
        let url = asset_url(&obj.hash, use_mirror)?;
        let spec = TaskSpec::new(format!("asset {logical_path}"), url, dest)
            .with_sha1(obj.hash.clone())
            .with_size(obj.size)
            .with_priority(Priority::Normal)
            .with_tag("mc-assets");
        tasks.push(spec);
    }
    Ok(tasks)
}

/// 为版本 JSON 的 `assetIndex` 生成索引文件下载任务。
///
/// 落盘到 `<assets>/indexes/<id>.json`，优先级 Critical（后续任务依赖它）。
pub fn asset_index_task(
    info: &AssetIndexInfo,
    assets_dir: &Path,
    use_mirror: bool,
) -> CoreResult<TaskSpec> {
    if info.id.trim().is_empty() || info.url.trim().is_empty() {
        return Err(CoreError::game("版本 JSON 缺少 assetIndex 的 id 或 url"));
    }
    let mut spec = TaskSpec::new(
        format!("asset-index {}", info.id),
        manifest::mirror_url(&info.url, use_mirror),
        assets_dir.join("indexes").join(format!("{}.json", info.id)),
    )
    .with_priority(Priority::Critical)
    .with_tag("mc-assets");
    if let Some(sha1) = &info.sha1 {
        spec = spec.with_sha1(sha1.clone());
    }
    if let Some(size) = info.size {
        if size > 0 {
            spec = spec.with_size(size);
        }
    }
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures;

    #[test]
    fn parse_asset_index_fixture() {
        let index = parse_asset_index(test_fixtures::ASSET_INDEX).unwrap();
        assert_eq!(index.objects.len(), 3);
        let obj = index.objects.get("pack.mcmeta").unwrap();
        assert_eq!(obj.size, 3784);
        assert_eq!(obj.hash, "9ea1b80ddb116f0355d5f9107ba8c6c4d20b44f5");
    }

    #[test]
    fn asset_object_path_layout() {
        let p = asset_object_path("9EA1B80DDB116F0355D5F9107BA8C6C4D20B44F5").unwrap();
        assert_eq!(
            p,
            PathBuf::from("objects/9e/9ea1b80ddb116f0355d5f9107ba8c6c4d20b44f5")
        );
    }

    #[test]
    fn asset_url_official_and_mirror() {
        let hash = "9ea1b80ddb116f0355d5f9107ba8c6c4d20b44f5";
        assert_eq!(
            asset_url(hash, false).unwrap(),
            format!("{ASSETS_BASE}/9e/{hash}")
        );
        // BMCLAPI 重写：<前2位>/<hash> 挂在 /assets 下
        assert_eq!(
            asset_url(hash, true).unwrap(),
            format!("{ASSETS_MIRROR}/9e/{hash}")
        );
    }

    #[test]
    fn bad_hash_rejected() {
        assert!(asset_url("a", false).is_err()); // 太短
        assert!(asset_url("zzzz", false).is_err()); // 非十六进制
        assert!(asset_object_path("").is_err());
    }

    #[test]
    fn asset_tasks_dedupe_by_hash() {
        let index = parse_asset_index(test_fixtures::ASSET_INDEX).unwrap();
        let tasks = asset_tasks(&index, Path::new("/data/zynova/games/assets"), false).unwrap();
        // 3 个逻辑路径但两个对象同 hash → 去重后 2 个任务
        assert_eq!(tasks.len(), 2);
        let click = tasks
            .iter()
            .find(|t| t.name.contains("minecraft/sounds/random/click.ogg"))
            .unwrap();
        assert_eq!(
            click.dest,
            PathBuf::from(
                "/data/zynova/games/assets/objects/9e/9ea1b80ddb116f0355d5f9107ba8c6c4d20b44f5"
            )
        );
        assert_eq!(
            click.sha1.as_deref(),
            Some("9ea1b80ddb116f0355d5f9107ba8c6c4d20b44f5")
        );
        assert_eq!(click.expected_size, Some(3784));
        assert_eq!(click.tag.as_deref(), Some("mc-assets"));
        assert!(click.sources[0].starts_with("https://resources.download.minecraft.net/"));
    }

    #[test]
    fn asset_index_task_uses_mirror_and_layout() {
        let v = crate::version_json::parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        let info = v.asset_index.as_ref().unwrap();
        let official = asset_index_task(info, Path::new("/assets"), false).unwrap();
        assert_eq!(official.dest, PathBuf::from("/assets/indexes/5.json"));
        assert!(official.sources[0].starts_with("https://piston-meta.mojang.com/"));
        assert_eq!(
            official.sha1.as_deref(),
            Some("4046abb2677b6e2d1c2a2b7d0e4f5f6a7b8c9d0e")
        );

        let mirrored = asset_index_task(info, Path::new("/assets"), true).unwrap();
        assert!(mirrored.sources[0].starts_with(manifest::BMCLAPI_BASE));
    }

    #[test]
    fn asset_index_task_requires_id_and_url() {
        let info = AssetIndexInfo::default();
        assert!(asset_index_task(&info, Path::new("/assets"), false).is_err());
    }
}
