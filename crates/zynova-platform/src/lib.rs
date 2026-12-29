// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-platform：唯一允许接触操作系统的边界层。
//!
//! - 桌面（含开发环境）：[`DesktopPlatform`]，目录走系统数据目录。
//! - Android：[`AndroidPlatform`]（jni 桥接），由 `zynova-android` 入口在启动时注入。
//!
//! 业务 crate 只依赖这里的 trait，不直接写 JNI。

pub mod desktop;

#[cfg(target_os = "android")]
pub mod android;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::RwLock;
use zynova_core::CoreResult;

/// 平台能力抽象。实现必须可在多线程调用。
pub trait Platform: Send + Sync {
    /// 应用私有基础目录（其余目录由 core::Paths 基于它派生）。
    fn app_base_dir(&self) -> CoreResult<PathBuf>;

    /// 通过系统分享框架（SAF）读取一个内容 URI。
    fn saf_read(&self, uri: &str) -> CoreResult<Vec<u8>>;

    /// 通过 SAF 写入一个内容 URI。
    fn saf_write(&self, uri: &str, data: &[u8]) -> CoreResult<()>;

    /// 发送系统通知（Android 上会自动建通知渠道）。
    fn notify(&self, title: &str, body: &str) -> CoreResult<()>;

    /// 用外部应用打开链接（浏览器 / 商店等）。
    fn open_url(&self, url: &str) -> CoreResult<()>;

    /// 轻量提示（Android Toast；桌面为日志）。
    fn toast(&self, message: &str) -> CoreResult<()>;

    /// 平台名（诊断与关于页用）。
    fn name(&self) -> &'static str;

    /// 本项目公共游戏根目录（Android：`/storage/emulated/0/ZyNovaRust`）。
    /// 桌面返回 None，使用默认 `base/games`。
    fn public_games_dir(&self) -> Option<PathBuf> {
        None
    }

    /// 确保公共存储可写（Android 11+ 需要「所有文件访问」权限）。
    /// 返回 Err 表示尚无权限（实现可以顺带引导用户去授权页面）。
    fn ensure_external_storage(&self) -> CoreResult<()> {
        Ok(())
    }

    /// 启动游戏（Android：交给内置的上游启动引擎执行）。
    ///
    /// `games_dir` 是游戏根目录；`version` 是版本 ID；`username` / `uuid` 是当前账号。
    fn launch_game(
        &self,
        games_dir: &str,
        version: &str,
        username: &str,
        uuid: &str,
    ) -> CoreResult<()> {
        let _ = (games_dir, version, username, uuid);
        Err(zynova_core::CoreError::platform(
            "当前平台不支持通过启动引擎启动游戏",
        ))
    }
}

static CURRENT: RwLock<Option<Arc<dyn Platform>>> = RwLock::new(None);

/// 注册平台实现（应用启动时调用一次；重复调用以后者为准）。
pub fn set_platform(p: Arc<dyn Platform>) {
    *CURRENT.write() = Some(p);
}

/// 取当前平台；未注册时返回桌面默认实现。
pub fn current() -> Arc<dyn Platform> {
    if let Some(p) = CURRENT.read().clone() {
        return p;
    }
    Arc::new(desktop::DesktopPlatform)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 平台是全局单例：串行执行测试，避免互相覆盖导致偶发失败。
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn desktop_is_default() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let p = current();
        assert_eq!(p.name(), "desktop");
        let base = p.app_base_dir().unwrap();
        assert!(!base.as_os_str().is_empty());
    }

    #[test]
    fn set_platform_overrides() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        struct Fake;
        impl Platform for Fake {
            fn app_base_dir(&self) -> CoreResult<PathBuf> {
                Ok(PathBuf::from("/tmp/fake"))
            }
            fn saf_read(&self, _uri: &str) -> CoreResult<Vec<u8>> {
                Err(zynova_core::CoreError::platform("fake"))
            }
            fn saf_write(&self, _uri: &str, _data: &[u8]) -> CoreResult<()> {
                Err(zynova_core::CoreError::platform("fake"))
            }
            fn notify(&self, _t: &str, _b: &str) -> CoreResult<()> {
                Ok(())
            }
            fn open_url(&self, _u: &str) -> CoreResult<()> {
                Ok(())
            }
            fn toast(&self, _m: &str) -> CoreResult<()> {
                Ok(())
            }
            fn name(&self) -> &'static str {
                "fake"
            }
        }
        set_platform(Arc::new(Fake));
        assert_eq!(current().name(), "fake");
        // 恢复默认，避免影响其它测试
        *CURRENT.write() = None;
    }
}
