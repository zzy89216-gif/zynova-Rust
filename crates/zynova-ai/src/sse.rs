// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 增量 SSE 解析器：支持任意字节切块、跨块事件、CRLF、多行 data。

use serde::Deserialize;
use zynova_core::{CoreError, CoreResult};

use crate::protocol::{ChatMessage, ToolCall};

/// 喂字节、吐事件。`data: ` 行累积，空行分发事件；其余字段忽略。
#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    data_lines: Vec<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂入一段字节，返回本次完成的事件 data 负载列表。
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some((content_len, total_len)) = find_line_end(&self.buf) {
            let line_bytes: Vec<u8> = self.buf.drain(..total_len).collect();
            let line = String::from_utf8_lossy(&line_bytes[..content_len]).into_owned();
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                if !self.data_lines.is_empty() {
                    events.push(self.data_lines.join("\n"));
                    self.data_lines.clear();
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                let payload = rest.strip_prefix(' ').unwrap_or(rest);
                self.data_lines.push(payload.to_string());
            }
        }
        events
    }
}

/// 找一行结尾：返回 (内容长度, 含换行的总长度)。
fn find_line_end(buf: &[u8]) -> Option<(usize, usize)> {
    let nl = buf.iter().position(|b| *b == b'\n')?;
    let content = if nl > 0 && buf[nl - 1] == b'\r' {
        nl - 1
    } else {
        nl
    };
    Some((content, nl + 1))
}

/// 解析 chat.completion.chunk 的 data 负载。
/// 返回 `None` 表示 `[DONE]` 或无有效增量。
pub fn parse_chat_delta(data: &str) -> CoreResult<Option<ChatMessage>> {
    if data.trim() == "[DONE]" {
        return Ok(None);
    }
    #[derive(Deserialize)]
    struct Chunk {
        #[serde(default)]
        choices: Vec<Choice>,
    }
    #[derive(Deserialize)]
    struct Choice {
        #[serde(default)]
        delta: Delta,
    }
    #[derive(Deserialize, Default)]
    struct Delta {
        #[serde(default)]
        content: Option<String>,
        #[serde(default)]
        tool_calls: Vec<ToolCall>,
    }
    let chunk: Chunk =
        serde_json::from_str(data).map_err(|e| CoreError::ai(format!("流式响应解析失败: {e}")))?;
    let Some(choice) = chunk.choices.into_iter().next() else {
        return Ok(None);
    };
    let delta = choice.delta;
    if delta.content.is_none() && delta.tool_calls.is_empty() {
        return Ok(None);
    }
    Ok(Some(ChatMessage {
        role: "assistant".into(),
        content: delta.content,
        tool_calls: if delta.tool_calls.is_empty() {
            None
        } else {
            Some(delta.tool_calls)
        },
        tool_call_id: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_across_chunk_boundaries() {
        let mut p = SseParser::new();
        assert!(p.push(b"data: {\"a").is_empty());
        let events = p.push(b"\": 1}\n\ndata: [DONE]\n\n");
        assert_eq!(events, vec![r#"{"a": 1}"#, "[DONE]"]);
    }

    #[test]
    fn handles_crlf_and_multiline_data() {
        let mut p = SseParser::new();
        let events = p.push(b"event: x\r\ndata: line1\r\ndata: line2\r\n\r\n");
        assert_eq!(events, vec!["line1\nline2"]);
    }

    #[test]
    fn parse_delta_text() {
        let msg = parse_chat_delta(r#"{"choices":[{"delta":{"content":"你"}}]}"#)
            .unwrap()
            .unwrap();
        assert_eq!(msg.content.as_deref(), Some("你"));
    }

    #[test]
    fn parse_delta_tool_call_fragment() {
        let msg = parse_chat_delta(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"echo","arguments":"{\"x\":"}}]}}]}"#,
        )
        .unwrap()
        .unwrap();
        let tc = &msg.tool_calls.unwrap()[0];
        assert_eq!(tc.id, "c1");
        assert_eq!(tc.function.name, "echo");
        assert_eq!(tc.function.arguments, r#"{"x":"#);
    }

    #[test]
    fn done_yields_none() {
        assert!(parse_chat_delta("[DONE]").unwrap().is_none());
        assert!(parse_chat_delta(r#"{"choices":[]}"#).unwrap().is_none());
    }
}
