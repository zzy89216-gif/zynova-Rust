// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 配置管理器：加载、更新、保存（原子写 + 备份 + 损坏自愈）。

use std::path::{Path, PathBuf};

use parking_lot::RwLock;
use tracing::{info, warn};

use crate::fsutil::atomic_write;
use crate::model::{migrate_value, AppConfig, ConfigError};

/// 线程安全的配置管理器。`get` 返回快照；`update` 原子地"改-存-生效"。
pub struct ConfigManager {
    path: PathBuf,
    config: RwLock<AppConfig>,
}

impl ConfigManager {
    /// 从 `path` 加载配置；文件缺失时创建默认配置并落盘；
    /// 文件损坏时隔离现场（`.corrupt-<时间>`），回退 `.bak` 或默认值。
    pub fn load_or_create(path: impl Into<PathBuf>) -> Result<Self, ConfigError> {
        let path = path.into();
        let cfg = Self::load_from_disk(&path)?;
        Ok(Self {
            path,
            config: RwLock::new(cfg),
        })
    }

    fn load_from_disk(path: &Path) -> Result<AppConfig, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => match Self::parse_and_migrate(&text) {
                Ok(cfg) => Ok(cfg),
                Err(e) => {
                    warn!("配置解析失败（{}），尝试回退备份: {e}", path.display());
                    Self::quarantine(path);
                    Self::load_backup_or_default(path)
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                info!("配置不存在，创建默认配置: {}", path.display());
                let cfg = AppConfig::default();
                Self::save_to(path, &cfg)?;
                Ok(cfg)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn parse_and_migrate(text: &str) -> Result<AppConfig, ConfigError> {
        let mut value: toml::Value =
            toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        migrate_value(&mut value)?;
        let cfg = value
            .try_into::<AppConfig>()
            .map_err(|e| ConfigError::Parse(e.to_string()))?;
        Ok(cfg)
    }

    /// 把损坏文件改名隔离（保留现场供用户反馈），失败仅告警。
    fn quarantine(path: &Path) {
        let stamp = chrono::Utc::now().timestamp_millis();
        let target = path.with_extension(format!("toml.corrupt-{stamp}"));
        if let Err(e) = std::fs::rename(path, &target) {
            warn!("隔离损坏配置失败: {e}");
        } else {
            warn!("已隔离损坏配置 → {}", target.display());
        }
    }

    fn load_backup_or_default(path: &Path) -> Result<AppConfig, ConfigError> {
        let bak = backup_path(path);
        if let Ok(text) = std::fs::read_to_string(&bak) {
            if let Ok(cfg) = Self::parse_and_migrate(&text) {
                info!("已从备份恢复配置: {}", bak.display());
                Self::save_to(path, &cfg)?;
                return Ok(cfg);
            }
        }
        let cfg = AppConfig::default();
        Self::save_to(path, &cfg)?;
        Ok(cfg)
    }

    fn save_to(path: &Path, cfg: &AppConfig) -> Result<(), ConfigError> {
        let text = toml::to_string_pretty(cfg).map_err(|e| ConfigError::Parse(e.to_string()))?;
        atomic_write(path, text.as_bytes(), None)?;
        Ok(())
    }

    /// 配置文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 当前配置快照。
    pub fn get(&self) -> AppConfig {
        self.config.read().clone()
    }

    /// 原子更新：先在副本上修改并保存成功，再替换内存值。
    pub fn update<F>(&self, f: F) -> Result<(), ConfigError>
    where
        F: FnOnce(&mut AppConfig),
    {
        let mut next = self.config.read().clone();
        f(&mut next);
        next.schema_version = crate::model::CURRENT_SCHEMA_VERSION;
        Self::save_to(&self.path, &next)?;
        *self.config.write() = next;
        Ok(())
    }

    /// 手动触发一次保存（例如迁移后立即持久化）。
    pub fn save(&self) -> Result<(), ConfigError> {
        let cfg = self.config.read().clone();
        Self::save_to(&self.path, &cfg)
    }
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("toml.bak")
}

/// 保存时同时刷新 `.bak` 备份（供 update 使用）。
impl ConfigManager {
    fn save_with_backup(path: &Path, cfg: &AppConfig) -> Result<(), ConfigError> {
        let text = toml::to_string_pretty(cfg).map_err(|e| ConfigError::Parse(e.to_string()))?;
        atomic_write(path, text.as_bytes(), None)?;
        // 备份保持“最近一次成功写入”的内容：主文件被外部改坏时可自动恢复。
        if let Err(e) = atomic_write(&backup_path(path), text.as_bytes(), None) {
            warn!("更新配置备份失败: {e}");
        }
        Ok(())
    }

    /// 原子更新（带备份）。
    pub fn update_with_backup<F>(&self, f: F) -> Result<(), ConfigError>
    where
        F: FnOnce(&mut AppConfig),
    {
        let mut next = self.config.read().clone();
        f(&mut next);
        next.schema_version = crate::model::CURRENT_SCHEMA_VERSION;
        Self::save_with_backup(&self.path, &next)?;
        *self.config.write() = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zynova-cfg-{tag}-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_default_when_missing() {
        let dir = tmp_dir("missing");
        let path = dir.join("config.toml");
        let mgr = ConfigManager::load_or_create(&path).unwrap();
        assert_eq!(mgr.get(), AppConfig::default());
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_persists() {
        let dir = tmp_dir("update");
        let path = dir.join("config.toml");
        let mgr = ConfigManager::load_or_create(&path).unwrap();
        mgr.update_with_backup(|c| c.general.language = "en-US".into())
            .unwrap();
        drop(mgr);
        let mgr2 = ConfigManager::load_or_create(&path).unwrap();
        assert_eq!(mgr2.get().general.language, "en-US");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_recovers_from_backup() {
        let dir = tmp_dir("corrupt");
        let path = dir.join("config.toml");
        let mgr = ConfigManager::load_or_create(&path).unwrap();
        mgr.update_with_backup(|c| c.download.concurrent_tasks = 7)
            .unwrap();
        // 写入垃圾内容模拟损坏
        std::fs::write(&path, b"{{{ not toml !!!").unwrap();
        drop(mgr);
        let mgr2 = ConfigManager::load_or_create(&path).unwrap();
        assert_eq!(mgr2.get().download.concurrent_tasks, 7);
        // 损坏现场被隔离
        let quarantined = std::fs::read_dir(&dir).unwrap().count();
        assert!(quarantined >= 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v1_config_migrates_on_load() {
        let dir = tmp_dir("v1");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "schema_version = 1\ntheme = \"light\"\n\n[general]\nlanguage = \"zh-CN\"\n",
        )
        .unwrap();
        let mgr = ConfigManager::load_or_create(&path).unwrap();
        let cfg = mgr.get();
        assert_eq!(cfg.appearance.theme, "light");
        assert_eq!(cfg.schema_version, crate::model::CURRENT_SCHEMA_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
