// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-update：应用更新链。
//!
//! 流程：检查 GitHub Releases → 版本比较（带节流缓存）→
//! 通过下载引擎下载新 APK（含大小/校验）→ 平台层用该文件发起安装。
//!
//! 只依赖本仓库的 Release，不在云端存任何用户数据。

pub mod release;
pub mod service;

pub use release::{is_newer, parse_version, ReleaseAsset, ReleaseInfo};
pub use service::UpdateService;
