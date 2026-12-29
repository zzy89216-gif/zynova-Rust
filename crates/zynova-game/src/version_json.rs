// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 版本 JSON 强类型模型。
//!
//! 对应 Mojang 官方客户端版本 JSON：1.13+ 的 `arguments` 与老版本的
//! `minecraftArguments` 都在模型内。serde 全部宽容：未知字段忽略、缺失字段
//! 取默认值，保证新版本新增字段不会导致解析失败。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use zynova_core::{CoreError, CoreResult};

use crate::rules::Rule;

/// 完整版本 JSON 模型（客户端）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VersionJson {
    /// 版本 ID，如 `1.20.1`。
    pub id: String,
    /// 主类。
    #[serde(rename = "mainClass")]
    pub main_class: String,
    /// 1.8.x 及更早的游戏参数占位串（1.13+ 为 None，改用 `arguments`）。
    #[serde(rename = "minecraftArguments")]
    pub minecraft_arguments: Option<String>,
    /// 1.13+ 的结构化启动参数。
    pub arguments: Option<Arguments>,
    /// 资产索引元信息。
    #[serde(rename = "assetIndex")]
    pub asset_index: Option<AssetIndexInfo>,
    /// 资产索引版本名（如 `5`），`assetIndex` 缺失时的回退。
    pub assets: Option<String>,
    /// 客户端 / 服务端 / 混淆映射下载信息。
    pub downloads: Option<Downloads>,
    /// 库列表。
    pub libraries: Vec<Library>,
    /// 发布时间（RFC 3339）。
    #[serde(rename = "releaseTime")]
    pub release_time: String,
    /// 版本类型（release / snapshot / old_beta / old_alpha）。
    #[serde(rename = "type")]
    pub kind: String,
    /// 继承的父版本 ID（Fabric / Forge 叠加版本使用）。
    #[serde(rename = "inheritsFrom")]
    pub inherits_from: Option<String>,
}

/// 1.13+ 的结构化启动参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Arguments {
    /// 游戏参数（传给主类）。
    #[serde(default)]
    pub game: Vec<GameArg>,
    /// JVM 参数。
    #[serde(default)]
    pub jvm: Vec<GameArg>,
}

/// 参数数组的一个元素：纯字符串，或带规则与值的对象。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GameArg {
    /// 纯字符串参数（无规则，无条件生效）。
    Plain(String),
    /// 对象参数：值可为字符串或字符串数组，可带 `rules`。
    Ruled {
        /// 参数值（单个字符串或字符串数组）。
        value: ArgValue,
        /// 生效规则（缺省为空 = 无条件生效）。
        #[serde(default)]
        rules: Vec<Rule>,
    },
}

/// 参数值：字符串或字符串数组。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgValue {
    /// 单个字符串。
    Single(String),
    /// 字符串数组（如 `["--width", "${resolution_width}"]`）。
    Multiple(Vec<String>),
}

/// 版本 JSON 内的资产索引元信息。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AssetIndexInfo {
    /// 索引 ID（如 `5`），决定 `--assetIndex` 与索引文件名。
    pub id: String,
    /// 索引 JSON 下载地址。
    pub url: String,
    /// 索引 SHA-1。
    pub sha1: Option<String>,
    /// 索引文件大小（字节）。
    pub size: Option<u64>,
    /// 全部资产总大小（字节）。
    #[serde(rename = "totalSize")]
    pub total_size: Option<u64>,
}

/// 版本各构件下载信息。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Downloads {
    /// 客户端 jar。
    pub client: Option<DownloadInfo>,
    /// 服务端 jar。
    pub server: Option<DownloadInfo>,
    /// 客户端混淆映射。
    #[serde(rename = "client_mappings")]
    pub client_mappings: Option<DownloadInfo>,
    /// 服务端混淆映射。
    #[serde(rename = "server_mappings")]
    pub server_mappings: Option<DownloadInfo>,
}

/// 单个下载构件。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadInfo {
    /// 下载地址。
    pub url: String,
    /// SHA-1 校验值。
    pub sha1: Option<String>,
    /// 文件大小（字节）。
    pub size: Option<u64>,
}

/// 版本 JSON 的库条目。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    /// maven 坐标（group:artifact:version[:classifier]）。
    pub name: String,
    /// 下载信息（新版本 JSON）。
    pub downloads: Option<LibraryDownloads>,
    /// 生效规则。
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// natives 分类器映射（OS 名 → 分类器），存在时该库需要解包 natives。
    pub natives: Option<BTreeMap<String, String>>,
    /// 自定义 maven 仓库根地址（如 Fabric / Forge 库源）。
    pub url: Option<String>,
}

/// 库下载信息（主构件 + 分类器构件）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryDownloads {
    /// 主构件。
    pub artifact: Option<DownloadArtifact>,
    /// 分类器构件（natives 等）。
    pub classifiers: Option<BTreeMap<String, DownloadArtifact>>,
}

/// 分类器构件。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadArtifact {
    /// 相对库根目录的路径。
    pub path: Option<String>,
    /// 下载地址。
    pub url: String,
    /// SHA-1。
    pub sha1: Option<String>,
    /// 大小（字节）。
    pub size: Option<u64>,
}

/// 解析版本 JSON（宽容模式：未知字段忽略、缺失字段取默认值）。
///
/// 仅强校验 `id` 非空。
pub fn parse_version_json(text: &str) -> CoreResult<VersionJson> {
    let json: VersionJson = serde_json::from_str(text)
        .map_err(|e| CoreError::game(format!("版本 JSON 解析失败: {e}")))?;
    if json.id.trim().is_empty() {
        return Err(CoreError::game("版本 JSON 缺少 id"));
    }
    Ok(json)
}

impl VersionJson {
    /// 资产索引名：优先 `assetIndex.id`，回退 `assets`，最终 `legacy`。
    pub fn asset_index_id(&self) -> &str {
        if let Some(idx) = &self.asset_index {
            if !idx.id.is_empty() {
                return idx.id.as_str();
            }
        }
        if let Some(assets) = &self.assets {
            if !assets.is_empty() {
                return assets.as_str();
            }
        }
        "legacy"
    }

    /// 游戏参数列表（无则空切片）。
    pub fn game_arguments(&self) -> &[GameArg] {
        self.arguments
            .as_ref()
            .map(|a| a.game.as_slice())
            .unwrap_or(&[])
    }

    /// JVM 参数列表（无则空切片）。
    pub fn jvm_arguments(&self) -> &[GameArg] {
        self.arguments
            .as_ref()
            .map(|a| a.jvm.as_slice())
            .unwrap_or(&[])
    }

    /// 客户端 jar 下载信息。
    pub fn client_download(&self) -> Option<&DownloadInfo> {
        self.downloads.as_ref().and_then(|d| d.client.as_ref())
    }
}

impl GameArg {
    /// 展开参数值（字符串或数组统一为字符串列表）。
    pub fn values(&self) -> Vec<&str> {
        match self {
            GameArg::Plain(s) => vec![s.as_str()],
            GameArg::Ruled { value, .. } => match value {
                ArgValue::Single(s) => vec![s.as_str()],
                ArgValue::Multiple(list) => list.iter().map(String::as_str).collect(),
            },
        }
    }

    /// 该参数的规则（纯字符串参数无规则，返回空切片）。
    pub fn rules(&self) -> &[Rule] {
        match self {
            GameArg::Plain(_) => &[],
            GameArg::Ruled { rules, .. } => rules,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures;

    #[test]
    fn parse_1_20_1_fixture() {
        let v = parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        assert_eq!(v.id, "1.20.1");
        assert_eq!(v.main_class, "net.minecraft.client.main.Main");
        assert_eq!(v.kind, "release");
        assert_eq!(v.asset_index_id(), "5");
        // 未知字段已被忽略（unknownFutureField 不在模型里也能解析成功）
        // arguments：game 22 个标准参数（11 对键值）+ 2 个带规则对象 = 24；jvm 7 项
        assert_eq!(v.game_arguments().len(), 24);
        assert_eq!(v.jvm_arguments().len(), 7);
        // 第一个 jvm 参数是带 osx 规则的对象
        let first = &v.jvm_arguments()[0];
        assert_eq!(first.values(), vec!["-XstartOnFirstThread"]);
        assert_eq!(first.rules().len(), 1);
        // 下载信息
        let client = v.client_download().unwrap();
        assert!(client.url.contains("piston-data.mojang.com"));
        assert_eq!(
            client.sha1.as_deref(),
            Some("0aa273f125224b8a1a8f6f4f0f3b8e6a5f4c3b2a")
        );
        // 库列表
        assert_eq!(v.libraries.len(), 4);
        assert!(v.minecraft_arguments.is_none());
        assert!(v.inherits_from.is_none());
    }

    #[test]
    fn parse_legacy_fixture() {
        let v = parse_version_json(test_fixtures::VERSION_LEGACY).unwrap();
        assert_eq!(v.id, "1.8.9");
        assert!(v.arguments.is_none());
        let legacy = v.minecraft_arguments.as_deref().unwrap();
        assert!(legacy.contains("${auth_player_name}"));
        assert_eq!(v.asset_index_id(), "1.8");
    }

    #[test]
    fn parse_inherits_from_version() {
        let json = r#"{
            "id": "fabric-1.20.1",
            "inheritsFrom": "1.20.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{"name": "net.fabricmc:fabric-loader:0.14.21"}]
        }"#;
        let v = parse_version_json(json).unwrap();
        assert_eq!(v.inherits_from.as_deref(), Some("1.20.1"));
        assert_eq!(v.libraries.len(), 1);
        // 无 assetIndex / assets 时回退 legacy
        assert_eq!(v.asset_index_id(), "legacy");
    }

    #[test]
    fn minimal_json_ok_but_missing_id_fails() {
        let v = parse_version_json(r#"{"id":"x","mainClass":"M","future":42}"#).unwrap();
        assert_eq!(v.main_class, "M");
        assert!(v.game_arguments().is_empty());
        assert!(parse_version_json(r#"{"mainClass":"M"}"#).is_err());
    }

    #[test]
    fn arg_value_shapes() {
        let json = r#"[
            "plain",
            {"value": "single"},
            {"value": ["a", "b"], "rules": [{"action": "allow"}]}
        ]"#;
        let args: Vec<GameArg> = serde_json::from_str(json).unwrap();
        assert_eq!(args[0].values(), vec!["plain"]);
        assert_eq!(args[1].values(), vec!["single"]);
        assert_eq!(args[2].values(), vec!["a", "b"]);
        assert_eq!(args[2].rules().len(), 1);
        assert!(args[0].rules().is_empty());
    }
}
