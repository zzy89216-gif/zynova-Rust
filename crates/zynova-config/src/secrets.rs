// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 敏感凭据存储：API Key、OAuth 令牌等。
//!
//! 设计约束：
//! - 独立文件（不与普通配置混存），Unix 下 0600 权限；
//! - 永不写入普通日志；`Debug` 输出自动脱敏；
//! - 不纳入普通云备份由平台层负责排除（Android 备份规则）。

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use parking_lot::RwLock;
use tracing::warn;
use zynova_core::CoreResult;

use crate::fsutil::atomic_write;

/// 凭据键值仓。值为明文存放于本地受保护文件（当前平台无更安全的系统级
/// 密钥环可用时这是基线），但**绝不**出现在日志、配置或备份清单中。
pub struct SecretsStore {
    path: PathBuf,
    entries: RwLock<BTreeMap<String, String>>,
}

impl SecretsStore {
    /// 从 `path` 加载（文件不存在则为空仓；损坏则隔离并视为空）。
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let entries = match std::fs::read(&path) {
            Ok(bytes) => match Self::parse(&bytes) {
                Some(map) => map,
                None => {
                    warn!("凭据文件损坏，已隔离并视为空: {}", path.display());
                    let stamp = chrono::Utc::now().timestamp_millis();
                    let _ = std::fs::rename(&path, path.with_extension(format!("corrupt-{stamp}")));
                    BTreeMap::new()
                }
            },
            Err(_) => BTreeMap::new(),
        };
        Self {
            path,
            entries: RwLock::new(entries),
        }
    }

    fn parse(bytes: &[u8]) -> Option<BTreeMap<String, String>> {
        let text = std::str::from_utf8(bytes).ok()?;
        let value: toml::Value = toml::from_str(text).ok()?;
        let table = value.get("secrets")?.as_table()?.clone();
        let mut map = BTreeMap::new();
        for (k, v) in table {
            if let Some(s) = v.as_str() {
                map.insert(k, s.to_string());
            }
        }
        Some(map)
    }

    fn persist(&self) -> CoreResult<()> {
        let mut table = toml::Table::new();
        for (k, v) in self.entries.read().iter() {
            table.insert(k.clone(), toml::Value::String(v.clone()));
        }
        let mut root = toml::Table::new();
        root.insert("secrets".into(), toml::Value::Table(table));
        let text =
            toml::to_string_pretty(&root).map_err(|e| std::io::Error::other(e.to_string()))?;
        #[cfg(unix)]
        atomic_write(&self.path, text.as_bytes(), Some(0o600))?;
        #[cfg(not(unix))]
        atomic_write(&self.path, text.as_bytes(), None)?;
        Ok(())
    }

    /// 读取凭据。
    pub fn get(&self, key: &str) -> Option<String> {
        self.entries.read().get(key).cloned()
    }

    /// 写入凭据（立即持久化）。
    pub fn set(&self, key: impl Into<String>, value: impl Into<String>) -> CoreResult<()> {
        self.entries.write().insert(key.into(), value.into());
        self.persist()
    }

    /// 删除凭据，返回是否确实存在过。
    pub fn remove(&self, key: &str) -> CoreResult<bool> {
        let existed = self.entries.write().remove(key).is_some();
        if existed {
            self.persist()?;
        }
        Ok(existed)
    }

    /// 列出所有键名（不含值，可安全展示）。
    pub fn keys(&self) -> Vec<String> {
        self.entries.read().keys().cloned().collect()
    }

    /// 凭据文件路径。
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl fmt::Debug for SecretsStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 脱敏：只输出路径与条目数量，绝不输出值。
        f.debug_struct("SecretsStore")
            .field("path", &self.path)
            .field("entry_count", &self.entries.read().len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zynova-secrets-{tag}-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("secrets.toml")
    }

    #[test]
    fn roundtrip_and_reload() {
        let path = tmp("roundtrip");
        let store = SecretsStore::load(&path);
        store.set("ai_api_key", "sk-secret-123").unwrap();
        assert_eq!(store.get("ai_api_key").as_deref(), Some("sk-secret-123"));
        drop(store);
        let store2 = SecretsStore::load(&path);
        assert_eq!(store2.get("ai_api_key").as_deref(), Some("sk-secret-123"));
        assert!(store2.remove("ai_api_key").unwrap());
        assert!(store2.get("ai_api_key").is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn debug_never_leaks_values() {
        let path = tmp("debug");
        let store = SecretsStore::load(&path);
        store.set("k", "super-secret-value").unwrap();
        let dbg = format!("{store:?}");
        assert!(!dbg.contains("super-secret-value"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn file_permission_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let path = tmp("perm");
        let store = SecretsStore::load(&path);
        store.set("k", "v").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
