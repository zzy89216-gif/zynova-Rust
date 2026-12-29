// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 工具系统：注册表、权限模式、参数基础校验与结果截断。

use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::RwLock;
use zynova_core::CoreResult;

use crate::protocol::ToolFunction;

/// 一个可被 AI 调用的工具。
#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    /// JSON Schema（含 required 等）。
    fn parameters(&self) -> serde_json::Value;
    async fn execute(&self, args: serde_json::Value) -> CoreResult<String>;
}

/// 工具权限模式。
#[derive(Debug, Clone)]
pub enum PermissionMode {
    AllowAll,
    AllowList(Vec<String>),
    Deny,
}

impl PermissionMode {
    fn allows(&self, tool: &str) -> bool {
        match self {
            PermissionMode::AllowAll => true,
            PermissionMode::AllowList(list) => list.iter().any(|t| t == tool),
            PermissionMode::Deny => false,
        }
    }
}

/// 工具注册表。
pub struct ToolRegistry {
    tools: RwLock<Vec<Arc<dyn Tool>>>,
    max_result_len: usize,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: RwLock::new(Vec::new()),
            max_result_len: 8000,
        }
    }

    pub fn register(&self, tool: std::sync::Arc<dyn Tool>) {
        self.tools.write().push(tool);
    }

    pub fn get(&self, name: &str) -> Option<std::sync::Arc<dyn Tool>> {
        self.tools.read().iter().find(|t| t.name() == name).cloned()
    }

    pub fn all(&self) -> Vec<std::sync::Arc<dyn Tool>> {
        self.tools.read().clone()
    }

    /// 导出为协议里的工具描述。
    pub fn tool_definitions(&self) -> Vec<ToolFunction> {
        self.all()
            .into_iter()
            .map(|t| ToolFunction {
                name: t.name().to_string(),
                description: t.description().to_string(),
                parameters: t.parameters(),
            })
            .collect()
    }

    /// 执行工具：权限检查 → required 校验 → 执行 → 截断。
    /// 失败与拒绝都以字符串结果返回（作为 tool 消息回给模型），不 panic。
    pub async fn execute(
        &self,
        name: &str,
        args: serde_json::Value,
        permission: &PermissionMode,
    ) -> CoreResult<String> {
        if !permission.allows(name) {
            return Ok("用户未授权该工具，本次调用被拒绝。".into());
        }
        let Some(tool) = self.get(name) else {
            return Ok(format!("未找到工具 {name}"));
        };
        if let Some(obj) = args.as_object() {
            if let Some(required) = tool.parameters().get("required").and_then(|r| r.as_array()) {
                for key in required.iter().filter_map(|v| v.as_str()) {
                    if !obj.contains_key(key) {
                        return Ok(format!("参数缺少必填字段 {key}"));
                    }
                }
            }
        }
        let out = tool
            .execute(args)
            .await
            .unwrap_or_else(|e| format!("工具执行失败: {e}"));
        Ok(truncate(&out, self.max_result_len))
    }
}

/// 按 UTF-8 字符边界截断并附提示。
fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…\n（结果过长已截断）", &s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct EchoTool;

    #[async_trait]
    impl Tool for EchoTool {
        fn name(&self) -> &str {
            "echo"
        }
        fn description(&self) -> &str {
            "原样返回 text"
        }
        fn parameters(&self) -> serde_json::Value {
            json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            })
        }
        async fn execute(&self, args: serde_json::Value) -> CoreResult<String> {
            Ok(args
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string())
        }
    }

    #[tokio::test]
    async fn required_field_checked() {
        let reg = ToolRegistry::new();
        reg.register(Arc::new(EchoTool));
        let out = reg
            .execute("echo", json!({}), &PermissionMode::AllowAll)
            .await
            .unwrap();
        assert!(out.contains("缺少必填字段 text"));
    }

    #[tokio::test]
    async fn permission_modes() {
        let reg = ToolRegistry::new();
        reg.register(Arc::new(EchoTool));
        let deny = reg
            .execute("echo", json!({"text":"hi"}), &PermissionMode::Deny)
            .await
            .unwrap();
        assert!(deny.contains("未授权"));

        let list = reg
            .execute(
                "echo",
                json!({"text":"hi"}),
                &PermissionMode::AllowList(vec!["echo".into()]),
            )
            .await
            .unwrap();
        assert_eq!(list, "hi");
    }

    #[tokio::test]
    async fn long_result_truncated() {
        let reg = ToolRegistry::new();
        reg.register(Arc::new(EchoTool));
        let long = "长".repeat(10_000);
        let out = reg
            .execute("echo", json!({"text": long}), &PermissionMode::AllowAll)
            .await
            .unwrap();
        assert!(out.contains("已截断"));
        assert!(out.len() < 10_000);
    }

    #[test]
    fn definitions_exported() {
        let reg = ToolRegistry::new();
        reg.register(Arc::new(EchoTool));
        let defs = reg.tool_definitions();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].name, "echo");
    }
}
