// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 通用键值配置存储（M2：供上游 UI 经 JNI 读写，逐步接管 MMKV 设置）。
//!
//! 与 [`crate::ConfigManager`] 的类型化配置互补：这里存的是上游设置单元
//! 的原始字符串值（key 与上游 MMKV 保持一致），便于逐项迁移、随时回滚。
//! 持久化为 TOML，原子写入；文件损坏时隔离现场并从空表重建（调用方
//! 仍有 MMKV 旧值可回退播种）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::fsutil::atomic_write;
use crate::model::ConfigError;

#[derive(Debug, Default, Serialize, Deserialize)]
struct KvFile {
    #[serde(default)]
    values: BTreeMap<String, String>,
}

/// 线程安全的键值配置存储。`set` 先落盘成功再更新内存，失败不生效。
pub struct KvStore {
    path: PathBuf,
    values: RwLock<BTreeMap<String, String>>,
}

impl KvStore {
    /// 从 `path` 加载；文件缺失时以空表起步（首次 `set` 时落盘），
    /// 文件损坏时隔离现场（`.corrupt-<时间>`）并以空表起步。
    pub fn load_or_create(path: impl Into<PathBuf>) -> Result<Self, ConfigError> {
        let path = path.into();
        let values = match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<KvFile>(&text) {
                Ok(file) => file.values,
                Err(e) => {
                    warn!("键值配置解析失败（{}），隔离后重建: {e}", path.display());
                    quarantine(&path);
                    BTreeMap::new()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            path,
            values: RwLock::new(values),
        })
    }

    /// 配置文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取一个键；不存在返回 `None`。
    pub fn get(&self, key: &str) -> Option<String> {
        self.values.read().get(key).cloned()
    }

    /// 写入一个键并持久化。值未变化时跳过落盘。
    pub fn set(&self, key: &str, value: &str) -> Result<(), ConfigError> {
        let mut next = self.values.read().clone();
        if next.get(key).map(String::as_str) == Some(value) {
            return Ok(());
        }
        next.insert(key.to_string(), value.to_string());
        self.save(&next)?;
        *self.values.write() = next;
        Ok(())
    }

    /// 删除一个键并持久化；键不存在时无操作。
    pub fn remove(&self, key: &str) -> Result<(), ConfigError> {
        let mut next = self.values.read().clone();
        if next.remove(key).is_none() {
            return Ok(());
        }
        self.save(&next)?;
        *self.values.write() = next;
        Ok(())
    }

    /// 当前键的数量。
    pub fn len(&self) -> usize {
        self.values.read().len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.values.read().is_empty()
    }

    fn save(&self, values: &BTreeMap<String, String>) -> Result<(), ConfigError> {
        let file = KvFile {
            values: values.clone(),
        };
        let text = toml::to_string_pretty(&file).map_err(|e| ConfigError::Parse(e.to_string()))?;
        atomic_write(&self.path, text.as_bytes(), None)?;
        Ok(())
    }
}

/// 把损坏文件改名隔离（保留现场供用户反馈），失败仅告警。
fn quarantine(path: &Path) {
    let stamp = chrono::Utc::now().timestamp_millis();
    let target = path.with_extension(format!("toml.corrupt-{stamp}"));
    if let Err(e) = std::fs::rename(path, &target) {
        warn!("隔离损坏键值配置失败: {e}");
    } else {
        warn!("已隔离损坏键值配置 → {}", target.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zynova-kv-{tag}-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn set_get_and_persist() {
        let dir = tmp_dir("persist");
        let path = dir.join("kv.toml");
        let store = KvStore::load_or_create(&path).unwrap();
        assert!(store.is_empty());
        assert_eq!(store.get("missing"), None);
        store.set("language", "zh-CN").unwrap();
        store.set("dark_mode", "true").unwrap();
        assert_eq!(store.len(), 2);
        drop(store);

        let store2 = KvStore::load_or_create(&path).unwrap();
        assert_eq!(store2.get("language").as_deref(), Some("zh-CN"));
        assert_eq!(store2.get("dark_mode").as_deref(), Some("true"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overwrite_and_remove() {
        let dir = tmp_dir("overwrite");
        let path = dir.join("kv.toml");
        let store = KvStore::load_or_create(&path).unwrap();
        store.set("k", "v1").unwrap();
        store.set("k", "v2").unwrap();
        assert_eq!(store.get("k").as_deref(), Some("v2"));
        store.remove("k").unwrap();
        assert_eq!(store.get("k"), None);
        store.remove("k").unwrap();
        drop(store);

        let store2 = KvStore::load_or_create(&path).unwrap();
        assert!(store2.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_rebuilds_empty() {
        let dir = tmp_dir("corrupt");
        let path = dir.join("kv.toml");
        std::fs::write(&path, b"{{{ not toml !!!").unwrap();
        let store = KvStore::load_or_create(&path).unwrap();
        assert!(store.is_empty());
        store.set("k", "v").unwrap();
        assert_eq!(store.get("k").as_deref(), Some("v"));
        // 损坏现场被隔离
        assert!(std::fs::read_dir(&dir).unwrap().count() >= 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
