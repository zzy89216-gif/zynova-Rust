// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-mods：模组与资源包管理模块。
//!
//! - [`modrinth`]：Modrinth API v2 客户端（搜索 / 项目 / 版本 / 下载任务，响应缓存 + 限速）。
//! - [`curseforge`]：CurseForge API v1 客户端（API Key 由调用方注入，本模块不读凭据）。
//! - [`modpack`]：Modrinth `.mrpack` 整合包解析与安装计划；CurseForge 整合包解析（实验性声明）。
//! - [`local`]：本地模组 jar 识别（fabric / quilt / forge）、mods 目录管理（列表 / 启停 / 删除）。
//! - [`resource`]：资源包与光影包管理（`pack.mcmeta` 解析、扫描、删除）。
//! - [`resolve`]：依赖解析（required 依赖展开 + 防环 + 扁平下载清单）。
//! - [`cache`]：平台响应缓存辅助（`zynova-storage` 的 `resource_cache` 包装）。
//!
//! 所有落盘路径都经过 `zynova_core::safe_path` 校验；错误统一为
//! `zynova_core::{CoreError, CoreResult}`。

pub mod cache;
pub mod curseforge;
pub mod local;
pub mod modpack;
pub mod modrinth;
pub mod resolve;
pub mod resource;
