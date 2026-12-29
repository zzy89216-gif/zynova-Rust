// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-download：统一下载引擎。
//!
//! Minecraft 官方资源、Modrinth、CurseForge 等一切下载都走同一套任务接口：
//!
//! - 多任务并发 + 优先级队列（[`Priority`]）
//! - 大文件 HTTP Range 分段并行；断点续传（`.part` + `.part.meta.json`）
//! - SHA-1 完整性校验；磁盘空间预检
//! - 自动重试（指数退避）；暂停 / 恢复 / 取消
//! - 任务状态持久化到 SQLite，重启后自动恢复未完成任务
//! - 全程流式写盘，不把大文件读进内存
//!
//! 引擎必须在 tokio 运行时内创建（[`DownloadEngine::new`] 会启动调度器）。

pub mod engine;
pub mod events;
pub mod spec;

pub use engine::{DownloadEngine, EngineConfig, TaskSnapshot, TaskView};
pub use events::{DownloadEvent, Progress, TaskState};
pub use spec::{Priority, TaskId, TaskSpec};
