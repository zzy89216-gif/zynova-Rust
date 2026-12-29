// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-storage：结构化数据存储。
//!
//! SQLite 单文件数据库，带版本化 schema 迁移。所有查询走
//! [`Database`] 的同步方法（本地小数据量场景足够快，避免无谓的异步开销）；
//! 在异步上下文中大量调用时由上层用 `spawn_blocking` 包裹。

pub mod db;

pub use db::{
    AccountRow, ConversationRow, Database, DownloadRow, DownloadStart, InstanceRow, MessageRow,
};
