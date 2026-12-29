// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-ai：供应商无关的 AI 助手模块。
//!
//! - 协议只认 OpenAI 兼容格式（DeepSeek / 任何兼容端点都能用）；
//! - SSE 流式解析（自研增量解析器，支持跨块事件）；
//! - 工具调用（注册表 + 权限模式 + 参数基础校验）；
//! - Agent 循环（模型 ↔ 工具多轮，带轮数上限与取消）；
//! - 会话持久化（zynova-storage）。
//!
//! API Key 由调用方每次传入 provider 的 key 回调，本模块不落日志、不落盘。

pub mod agent;
pub mod conversation;
pub mod protocol;
pub mod provider;
pub mod sse;
pub mod tools;

pub use agent::{run_agent, AgentConfig, AgentEvent};
pub use conversation::ConversationStore;
pub use protocol::{ChatMessage, ChatRequest, FunctionCall, ToolCall, ToolFunction};
pub use provider::{ChatProvider, KeyProvider, OpenAiCompatProvider, StreamDelta};
pub use tools::{PermissionMode, Tool, ToolRegistry};
