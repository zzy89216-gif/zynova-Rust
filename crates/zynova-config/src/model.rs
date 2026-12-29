// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 配置模型：全部用户设置的结构定义 + 默认值 + 版本迁移。

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 当前配置结构版本。修改结构时：+1，并在 [`migrate_value`] 增加迁移步骤。
pub const CURRENT_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    #[error("配置解析失败: {0}")]
    Parse(String),

    #[error("配置非法: {0}")]
    Invalid(String),
}

/// 应用总配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub general: GeneralSettings,
    pub appearance: AppearanceSettings,
    pub download: DownloadSettings,
    pub network: NetworkSettings,
    pub java: JavaSettings,
    pub game: GameSettings,
    pub ai: AiSettings,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            general: GeneralSettings::default(),
            appearance: AppearanceSettings::default(),
            download: DownloadSettings::default(),
            network: NetworkSettings::default(),
            java: JavaSettings::default(),
            game: GameSettings::default(),
            ai: AiSettings::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    pub language: String,
    pub log_level: String,
    /// 关闭时退出前询问（桌面端）。
    pub confirm_exit: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            language: "zh-CN".into(),
            log_level: "info".into(),
            confirm_exit: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// "dark"（默认，深色优先）/ "light"。
    pub theme: String,
    /// 强调色（十六进制），默认蓝色。
    pub accent_color: String,
    /// 减弱动效（无障碍）。
    pub reduce_motion: bool,
    /// 字体缩放，1.0 为标准。
    pub font_scale: f32,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            accent_color: "#3B82F6".into(),
            reduce_motion: false,
            font_scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadSettings {
    /// 同时进行的下载任务数。
    pub concurrent_tasks: usize,
    /// 单个文件最大分段数。
    pub max_segments_per_file: usize,
    /// 小于该大小的文件不分段（字节）。
    pub segment_min_bytes: u64,
    /// 单任务最大重试次数。
    pub max_retries: u32,
    /// 下载完成后是否做哈希校验。
    pub verify_hash: bool,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        Self {
            concurrent_tasks: 3,
            max_segments_per_file: 8,
            segment_min_bytes: 8 * 1024 * 1024,
            max_retries: 5,
            verify_hash: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkSettings {
    pub user_agent: String,
    /// 国内网络优化：Minecraft 官方资源走 BMCLAPI 镜像。
    pub use_bmclapi_mirror: bool,
    /// 请求之间最小间隔（毫秒），保护公共 API。
    pub api_rate_limit_per_sec: f64,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            user_agent: format!("zynova-rust/{}", env!("CARGO_PKG_VERSION")),
            use_bmclapi_mirror: true,
            api_rate_limit_per_sec: 5.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JavaSettings {
    /// 自动下载缺失的 JRE（桌面端）。
    pub auto_download_jre: bool,
    /// 默认游戏内存下限（MB）。
    pub memory_min_mb: u32,
    /// 默认游戏内存上限（MB）。
    pub memory_max_mb: u32,
    /// 附加 JVM 参数。
    pub extra_jvm_args: Vec<String>,
}

impl Default for JavaSettings {
    fn default() -> Self {
        Self {
            auto_download_jre: true,
            memory_min_mb: 1024,
            memory_max_mb: 4096,
            extra_jvm_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    /// 默认渲染器："auto" / "mobileglues" / "zink" / "gl4es"。
    pub default_renderer: String,
    /// 启动游戏时显示日志窗口。
    pub show_game_log: bool,
    /// 游戏退出后保留日志的份数。
    pub keep_logs: u32,
}

impl Default for GameSettings {
    fn default() -> Self {
        Self {
            default_renderer: "auto".into(),
            show_game_log: true,
            keep_logs: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    /// OpenAI 兼容接口地址（供应商无关，默认 DeepSeek）。
    pub base_url: String,
    pub model: String,
    /// API Key 在 [`SecretsStore`] 中的键名（明文不落配置）。
    pub api_key_id: String,
    pub temperature: f32,
    /// 工具循环最大轮数（防失控）。
    pub max_tool_iterations: u32,
    /// 对话历史保留条数。
    pub history_limit: u32,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-chat".into(),
            api_key_id: "ai_api_key".into(),
            temperature: 0.7,
            max_tool_iterations: 10,
            history_limit: 50,
        }
    }
}

/// 把任意版本的配置值迁移到 [`CURRENT_SCHEMA_VERSION`]。
pub fn migrate_value(value: &mut toml::Value) -> Result<(), ConfigError> {
    let mut steps = 0;
    loop {
        let v = value
            .get("schema_version")
            .and_then(toml::Value::as_integer)
            .unwrap_or(1) as u32;
        if v == CURRENT_SCHEMA_VERSION {
            return Ok(());
        }
        if v > CURRENT_SCHEMA_VERSION {
            return Err(ConfigError::Invalid(format!(
                "未知配置版本 {v}（高于当前支持的 {CURRENT_SCHEMA_VERSION}）"
            )));
        }
        steps += 1;
        if steps > 32 {
            return Err(ConfigError::Invalid("配置迁移次数超限".into()));
        }
        match v {
            1 => migrate_v1_to_v2(value)?,
            other => return Err(ConfigError::Invalid(format!("未知配置版本 {other}"))),
        }
    }
}

/// v1 → v2：
/// - 顶层的 `theme` 字段移入 `appearance.theme`；
/// - `appearance.reduce_motion` 交给默认值补充；
/// - `schema_version` 升到 2。
fn migrate_v1_to_v2(value: &mut toml::Value) -> Result<(), ConfigError> {
    let table = value
        .as_table_mut()
        .ok_or_else(|| ConfigError::Invalid("配置根节点不是表".into()))?;
    if let Some(theme) = table.remove("theme") {
        let appearance = table
            .entry("appearance")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let Some(ap) = appearance.as_table_mut() {
            ap.insert("theme".into(), theme);
        }
    }
    table.insert("schema_version".into(), toml::Value::Integer(2));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_serializes_roundtrip() {
        let cfg = AppConfig::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(parsed, cfg);
        assert_eq!(parsed.schema_version, CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn migrate_v1_theme_moves_into_appearance() {
        let v1 = r#"
schema_version = 1
theme = "dark"

[general]
language = "zh-CN"
"#;
        let mut value: toml::Value = toml::from_str(v1).unwrap();
        migrate_value(&mut value).unwrap();
        assert_eq!(
            value
                .get("schema_version")
                .and_then(toml::Value::as_integer),
            Some(2)
        );
        let cfg: AppConfig = value.try_into().unwrap();
        assert_eq!(cfg.appearance.theme, "dark");
        assert_eq!(cfg.general.language, "zh-CN");
    }

    #[test]
    fn unknown_version_rejected() {
        let mut value: toml::Value = toml::from_str("schema_version = 99").unwrap();
        assert!(migrate_value(&mut value).is_err());
    }
}
