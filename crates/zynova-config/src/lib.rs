// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-config：配置系统。
//!
//! - TOML 格式，带 schema 版本与迁移链，旧版本配置自动升级。
//! - 原子写入：先写临时文件再改名，进程崩溃不会留下半截配置。
//! - 损坏自愈：配置损坏时隔离现场并回退备份或默认值。
//! - 敏感凭据（API Key、令牌）单独存放于 0600 权限文件，绝不写入普通配置或日志。

pub mod fsutil;
pub mod kv;
pub mod manager;
pub mod model;
pub mod secrets;

pub use kv::KvStore;
pub use manager::ConfigManager;
pub use model::{migrate_value, AppConfig, CURRENT_SCHEMA_VERSION};
pub use secrets::SecretsStore;
