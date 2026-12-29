// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! Agent 循环：模型 ↔ 工具多轮协作，带轮数上限与取消。

use tokio_util::sync::CancellationToken;
use zynova_core::CoreResult;

use crate::protocol::{ChatMessage, ChatRequest};
use crate::provider::{ChatProvider, StreamDelta};
use crate::tools::{PermissionMode, ToolRegistry};

/// Agent 事件（UI 用它渲染过程）。
#[derive(Debug, Clone)]
pub enum AgentEvent {
    TextDelta(String),
    ToolCallStart(String),
    ToolResult { tool: String, result: String },
    Finished,
}

/// Agent 运行参数。
#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub model: String,
    pub max_iterations: u32,
    pub temperature: Option<f32>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            model: "deepseek-chat".into(),
            max_iterations: 10,
            temperature: Some(0.7),
        }
    }
}

/// 运行 Agent 循环。`messages` 会被原地追加 assistant / tool 消息。
///
/// 结束条件：模型给出纯文本回复、取消、或达到 `max_iterations`（此时会
/// 追加一条明确的提示消息，不假装完成）。
pub async fn run_agent(
    provider: &dyn ChatProvider,
    registry: &ToolRegistry,
    messages: &mut Vec<ChatMessage>,
    cfg: &AgentConfig,
    permission: &PermissionMode,
    cancel: CancellationToken,
    mut on_event: impl FnMut(AgentEvent) + Send,
) -> CoreResult<()> {
    let definitions = registry.tool_definitions();
    let tools = if definitions.is_empty() {
        None
    } else {
        Some(definitions)
    };

    for _round in 0..cfg.max_iterations {
        if cancel.is_cancelled() {
            return Err(zynova_core::CoreError::Canceled);
        }
        let request = ChatRequest {
            model: cfg.model.clone(),
            messages: messages.clone(),
            tools: tools.clone(),
            temperature: cfg.temperature,
            stream: true,
        };

        let mut text_acc = String::new();
        let mut calls: Vec<crate::protocol::ToolCall> = Vec::new();
        {
            let mut on_delta = |delta: StreamDelta| -> bool {
                match delta {
                    StreamDelta::Text(t) => {
                        text_acc.push_str(&t);
                        on_event(AgentEvent::TextDelta(t));
                        true
                    }
                    StreamDelta::ToolCalls(c) => {
                        calls.extend(c);
                        true
                    }
                    StreamDelta::Done => true,
                }
            };
            provider
                .chat_stream(&request, cancel.clone(), &mut on_delta)
                .await?;
        }

        if calls.is_empty() {
            messages.push(ChatMessage::assistant_text(&text_acc));
            on_event(AgentEvent::Finished);
            return Ok(());
        }

        messages.push(ChatMessage {
            role: "assistant".into(),
            content: if text_acc.is_empty() {
                None
            } else {
                Some(text_acc)
            },
            tool_calls: Some(calls.clone()),
            tool_call_id: None,
        });

        for call in &calls {
            on_event(AgentEvent::ToolCallStart(call.function.name.clone()));
            let args: serde_json::Value =
                serde_json::from_str(&call.function.arguments).unwrap_or(serde_json::json!({}));
            let result = registry
                .execute(&call.function.name, args, permission)
                .await
                .unwrap_or_else(|e| format!("工具执行失败: {e}"));
            on_event(AgentEvent::ToolResult {
                tool: call.function.name.clone(),
                result: result.clone(),
            });
            messages.push(ChatMessage::tool_result(call.id.clone(), result));
        }
    }

    // 达到轮数上限：明确告知，不伪造结果
    let notice = "已达到工具调用轮数上限，本轮到此为止。请基于以上结果继续追问或给出新指令。";
    messages.push(ChatMessage::assistant_text(notice));
    on_event(AgentEvent::TextDelta(notice.to_string()));
    on_event(AgentEvent::Finished);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{ChatMessage, ToolCall};
    use crate::tools::{Tool, ToolRegistry};
    use async_trait::async_trait;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct EchoTool;

    #[async_trait]
    impl Tool for EchoTool {
        fn name(&self) -> &str {
            "echo"
        }
        fn description(&self) -> &str {
            "echo"
        }
        fn parameters(&self) -> serde_json::Value {
            json!({"type": "object", "required": ["text"]})
        }
        async fn execute(&self, args: serde_json::Value) -> CoreResult<String> {
            Ok(args
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string())
        }
    }

    /// 脚本化 Mock：按调用次序回放增量。
    struct MockProvider {
        script: Mutex<Vec<Vec<StreamDelta>>>,
        calls: AtomicUsize,
    }

    impl MockProvider {
        fn new(script: Vec<Vec<StreamDelta>>) -> Self {
            Self {
                script: Mutex::new(script),
                calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl ChatProvider for MockProvider {
        async fn chat_stream(
            &self,
            _req: &ChatRequest,
            _cancel: CancellationToken,
            on_delta: &mut (dyn FnMut(StreamDelta) -> bool + Send),
        ) -> CoreResult<()> {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst);
            let script = self.script.lock().unwrap().clone();
            for d in script.into_iter().nth(idx).unwrap_or_default() {
                on_delta(d);
            }
            Ok(())
        }

        async fn list_models(&self) -> CoreResult<Vec<String>> {
            Ok(vec!["mock".into()])
        }
    }

    fn tool_call(id: &str, text: &str) -> StreamDelta {
        StreamDelta::ToolCalls(vec![ToolCall {
            id: id.into(),
            index: 0,
            function: crate::protocol::FunctionCall {
                name: "echo".into(),
                arguments: json!({"text": text}).to_string(),
            },
            tool_call_id: None,
        }])
    }

    #[tokio::test]
    async fn tool_then_final_text() {
        let provider = MockProvider::new(vec![
            vec![
                StreamDelta::Text("让我查一下".into()),
                tool_call("c1", "你好"),
            ],
            vec![StreamDelta::Text("已处理：你好".into()), StreamDelta::Done],
        ]);
        let registry = ToolRegistry::new();
        registry.register(Arc::new(EchoTool));

        let mut messages = vec![ChatMessage::user("测试")];
        let mut events: Vec<AgentEvent> = Vec::new();
        run_agent(
            &provider,
            &registry,
            &mut messages,
            &AgentConfig::default(),
            &PermissionMode::AllowAll,
            CancellationToken::new(),
            |e| events.push(e),
        )
        .await
        .unwrap();

        // 工具确实被调用，最终文本来自第二轮
        assert!(events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolCallStart(n) if n == "echo")));
        assert!(events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta(t) if t.contains("已处理"))));
        assert!(matches!(events.last(), Some(AgentEvent::Finished)));
        // 消息序列：user → assistant(tool_calls) → tool → assistant
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[2].role, "tool");
    }

    #[tokio::test]
    async fn max_iterations_enforced() {
        let provider =
            MockProvider::new(vec![vec![tool_call("c1", "a")], vec![tool_call("c2", "b")]]);
        let registry = ToolRegistry::new();
        registry.register(Arc::new(EchoTool));

        let mut messages = vec![ChatMessage::user("测试")];
        run_agent(
            &provider,
            &registry,
            &mut messages,
            &AgentConfig {
                model: "mock".into(),
                max_iterations: 1,
                temperature: None,
            },
            &PermissionMode::AllowAll,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        let last = messages.last().unwrap();
        assert!(last
            .content
            .as_deref()
            .unwrap_or_default()
            .contains("轮数上限"));
    }

    #[tokio::test]
    async fn deny_mode_does_not_execute_tool() {
        let provider = MockProvider::new(vec![
            vec![tool_call("c1", "secret")],
            vec![StreamDelta::Text("ok".into())],
        ]);
        let registry = ToolRegistry::new();
        registry.register(Arc::new(EchoTool));

        let mut messages = vec![ChatMessage::user("测试")];
        let mut tool_results: Vec<String> = Vec::new();
        run_agent(
            &provider,
            &registry,
            &mut messages,
            &AgentConfig::default(),
            &PermissionMode::Deny,
            CancellationToken::new(),
            |e| {
                if let AgentEvent::ToolResult { result, .. } = e {
                    tool_results.push(result);
                }
            },
        )
        .await
        .unwrap();
        assert!(tool_results[0].contains("未授权"));
        assert!(!tool_results[0].contains("secret"));
    }
}
