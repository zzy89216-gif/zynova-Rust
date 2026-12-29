// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 桌面 / 通用平台实现：目录走系统数据目录，能力降级为日志或明确错误。

use std::path::PathBuf;

use zynova_core::{CoreError, CoreResult};

use crate::Platform;

/// 桌面默认实现（Linux / Windows / macOS 开发环境）。
pub struct DesktopPlatform;

impl Platform for DesktopPlatform {
    fn app_base_dir(&self) -> CoreResult<PathBuf> {
        if let Ok(home) = std::env::var("ZYNOVA_HOME") {
            if !home.trim().is_empty() {
                return Ok(PathBuf::from(home));
            }
        }
        dirs::data_dir()
            .map(|d| d.join("zynova"))
            .ok_or_else(|| CoreError::platform("无法确定系统数据目录"))
    }

    fn saf_read(&self, _uri: &str) -> CoreResult<Vec<u8>> {
        Err(CoreError::platform("桌面端不支持系统文件选择器（SAF）"))
    }

    fn saf_write(&self, _uri: &str, _data: &[u8]) -> CoreResult<()> {
        Err(CoreError::platform("桌面端不支持系统文件选择器（SAF）"))
    }

    fn notify(&self, title: &str, body: &str) -> CoreResult<()> {
        // 桌面端暂以日志承载通知；后续接系统托盘通知。
        tracing::info!(title, body, "[通知]");
        Ok(())
    }

    fn open_url(&self, url: &str) -> CoreResult<()> {
        #[cfg(target_os = "linux")]
        {
            let status = std::process::Command::new("xdg-open")
                .arg(url)
                .status()
                .map_err(|e| CoreError::platform(format!("打开链接失败: {e}")))?;
            if !status.success() {
                return Err(CoreError::platform("xdg-open 返回非零状态"));
            }
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(CoreError::platform(format!(
                "暂不支持在当前平台打开链接: {url}"
            )))
        }
    }

    fn toast(&self, message: &str) -> CoreResult<()> {
        tracing::info!(message, "[提示]");
        Ok(())
    }

    fn name(&self) -> &'static str {
        "desktop"
    }
}
