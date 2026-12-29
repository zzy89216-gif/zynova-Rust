// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-core：ZyNova Rust 的应用核心。
//!
//! 提供其余所有模块复用的基础设施：统一错误类型、事件总线、路径管理与安全校验。
//! 本 crate 不包含任何业务逻辑。

pub mod error;
pub mod event;
pub mod links;
pub mod paths;
pub mod safe_path;
pub mod util;

pub use error::{CoreError, CoreResult};
pub use event::{Event, EventBus, NotifyLevel};
pub use paths::Paths;
pub use util::{human_size, human_speed, now_millis};
