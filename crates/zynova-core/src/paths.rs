// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 路径管理：统一决定配置、数据、缓存、日志、游戏目录的位置。
//!
//! 全局单例模式：应用启动时调用 [`Paths::init`] 一次，之后各模块通过
//! [`Paths::global`] 取用。Android 上由平台层传入应用私有目录。

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::error::{CoreError, CoreResult};

static PATHS: OnceLock<Paths> = OnceLock::new();

/// 应用目录集合。所有落盘位置统一从这里出发，禁止各模块自行拼路径。
#[derive(Debug, Clone)]
pub struct Paths {
    base: PathBuf,
    /// 游戏根目录覆盖（Android 上为本项目公共目录 `/ZyNovaRust`）。
    games_override: Option<PathBuf>,
}

impl Paths {
    /// 初始化全局路径。`base` 为空时按平台选择默认目录；
    /// 环境变量 `ZYNOVA_HOME` 优先级最高（测试与高级用户用）。
    pub fn init(base: Option<PathBuf>) -> CoreResult<&'static Paths> {
        Self::init_with_games(base, None)
    }

    /// 初始化全局路径，并可选覆盖游戏根目录（Android 上指向本项目公共目录
    /// `/storage/emulated/0/ZyNovaRust`，不与上游原版 App 共用）。
    pub fn init_with_games(
        base: Option<PathBuf>,
        games_override: Option<PathBuf>,
    ) -> CoreResult<&'static Paths> {
        let base = match base {
            Some(b) => b,
            None => default_base()?,
        };
        PATHS
            .set(Paths {
                base,
                games_override,
            })
            .map_err(|_| CoreError::Config("路径已初始化，不能重复初始化".into()))?;
        Ok(PATHS.get().expect("刚刚 set 成功"))
    }

    /// 取全局实例；未初始化时返回 None（调用方应保证先初始化）。
    pub fn global() -> Option<&'static Paths> {
        PATHS.get()
    }

    /// 取全局实例；未初始化时 panic。仅用于确定已经初始化的场合。
    pub fn expect_global() -> &'static Paths {
        PATHS.get().expect("Paths 尚未初始化，请先调用 Paths::init")
    }

    /// 测试专用：直接构造实例（不注册全局）。
    pub fn with_base(base: PathBuf) -> Self {
        Self {
            base,
            games_override: None,
        }
    }

    /// 根目录。
    pub fn base(&self) -> &PathBuf {
        &self.base
    }

    /// 配置目录（config.toml 与备份）。
    pub fn config_dir(&self) -> PathBuf {
        self.base.join("config")
    }

    /// 数据目录（数据库、凭据等）。
    pub fn data_dir(&self) -> PathBuf {
        self.base.join("data")
    }

    /// 缓存目录（可随时删除）。
    pub fn cache_dir(&self) -> PathBuf {
        self.base.join("cache")
    }

    /// 日志目录。
    pub fn logs_dir(&self) -> PathBuf {
        self.base.join("logs")
    }

    /// 游戏根目录（`versions` / `libraries` / `assets` 及实例都在它下面）。
    pub fn games_dir(&self) -> PathBuf {
        self.games_override
            .clone()
            .unwrap_or_else(|| self.base.join("games"))
    }

    /// 游戏实例根目录（每个实例一个独立 .minecraft）。
    pub fn instances_dir(&self) -> PathBuf {
        self.games_dir().join("instances")
    }

    /// Java 运行时目录。
    pub fn jres_dir(&self) -> PathBuf {
        self.games_dir().join("runtimes")
    }

    /// 创建全部标准目录（幂等）。
    pub fn ensure_layout(&self) -> CoreResult<()> {
        for dir in [
            self.config_dir(),
            self.data_dir(),
            self.cache_dir(),
            self.logs_dir(),
            self.instances_dir(),
            self.jres_dir(),
        ] {
            std::fs::create_dir_all(&dir)?;
        }
        Ok(())
    }
}

fn default_base() -> CoreResult<PathBuf> {
    if let Ok(home) = std::env::var("ZYNOVA_HOME") {
        if !home.trim().is_empty() {
            return Ok(PathBuf::from(home));
        }
    }
    dirs::data_dir()
        .map(|d| d.join("zynova"))
        .ok_or_else(|| CoreError::Config("无法确定应用数据目录".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subdirs_are_under_base() {
        let base = std::env::temp_dir().join(format!("zynova-paths-{}", std::process::id()));
        let p = Paths::with_base(base.clone());
        assert_eq!(p.config_dir().parent(), Some(base.as_path()));
        assert_eq!(p.instances_dir(), base.join("games").join("instances"));
        assert!(p.ensure_layout().is_ok());
        assert!(p.instances_dir().is_dir());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn init_twice_fails() {
        let tmp = std::env::temp_dir().join(format!("zynova-init-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let r1 = Paths::init(Some(tmp.clone()));
        assert!(r1.is_ok());
        let r2 = Paths::init(Some(tmp.clone()));
        assert!(r2.is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
