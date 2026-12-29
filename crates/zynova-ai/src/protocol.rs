// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! OpenAI 兼容协议的请求 / 响应模型（serde 宽容解析，未知字段忽略）。

use serde::{Deserialize, Serialize};

/// 工具调用的函数描述。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FunctionCall {
    #[serde(default)]
    pub name: String,
    /// JSON 字符串（流式时可能分片到达，由上层拼接）。
    #[serde(default)]
    pub arguments: String,
}

/// 一次工具调用。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ToolCall {
    #[serde(default)]
    pub id: String,
    /// 流式增量中用于分片归属的下标。
    #[serde(default)]
    pub index: i64,
    #[serde(default)]
    pub function: FunctionCall,
    /// 仅 tool 角色消息使用：对应的调用 id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

/// 一条对话消息。role: system / user / assistant / tool
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(text.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(text.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn assistant_text(text: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: Some(text.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    /// 带工具调用的 assistant 消息。
    pub fn assistant_tool_calls(calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: None,
            tool_calls: Some(calls),
            tool_call_id: None,
        }
    }

    /// 工具执行结果消息（role=tool）。
    pub fn tool_result(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: Some(call_id.into()),
        }
    }
}

/// 提供给模型的工具描述。
#[derive(Debug, Clone, Serialize)]
pub struct ToolFunction {
    pub name: String,
    pub description: String,
    /// JSON Schema。
    pub parameters: serde_json::Value,
}

/// 一次对话请求。
#[derive(Debug, Clone, Serialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ToolFunction>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    pub stream: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_roundtrip() {
        let m = ChatMessage::tool_result("call-1", "结果");
        let json = serde_json::to_string(&m).unwrap();
        assert!(json.contains("\"tool_call_id\":\"call-1\""));
        let back: ChatMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(back.role, "tool");
    }

    #[test]
    fn assistant_tool_calls_serialize() {
        let m = ChatMessage::assistant_tool_calls(vec![ToolCall {
            id: "c1".into(),
            index: 0,
            function: FunctionCall {
                name: "echo".into(),
                arguments: r#"{"a":1}"#.into(),
            },
            tool_call_id: None,
        }]);
        let json = serde_json::to_string(&m).unwrap();
        assert!(json.contains("tool_calls"));
        let back: ChatMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tool_calls.unwrap()[0].function.name, "echo");
    }
}
