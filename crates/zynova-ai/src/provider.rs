// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! ChatProvider：对话提供方抽象 + OpenAI 兼容实现。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;
use zynova_core::{CoreError, CoreResult};

use crate::protocol::{ChatRequest, ToolCall};
use crate::sse::{parse_chat_delta, SseParser};

/// 流式增量。
#[derive(Debug, Clone)]
pub enum StreamDelta {
    /// 文本增量。
    Text(String),
    /// 流结束后拼装完整的工具调用集合。
    ToolCalls(Vec<ToolCall>),
    /// 流正常结束。
    Done,
}

/// API Key 提供者：每次调用时取，避免 Key 长驻内存或进入日志。
pub type KeyProvider = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// 对话提供方抽象。回调返回 false 表示调用方要求提前停止。
#[async_trait]
pub trait ChatProvider: Send + Sync {
    async fn chat_stream(
        &self,
        req: &ChatRequest,
        cancel: CancellationToken,
        on_delta: &mut (dyn FnMut(StreamDelta) -> bool + Send),
    ) -> CoreResult<()>;

    /// 列出可用模型（GET /models → data[].id）。
    async fn list_models(&self) -> CoreResult<Vec<String>>;
}

/// OpenAI 兼容实现（DeepSeek / 其它兼容端点）。
pub struct OpenAiCompatProvider {
    base_url: String,
    key_provider: KeyProvider,
    client: reqwest::Client,
}

impl OpenAiCompatProvider {
    pub fn new(
        base_url: impl Into<String>,
        key_provider: KeyProvider,
        client: reqwest::Client,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            key_provider,
            client,
        }
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}/{}", self.base_url.trim_end_matches('/'), path)
    }

    fn attach_auth(&self, mut rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(key) = (self.key_provider)() {
            // Key 只进请求头，绝不进日志或错误信息
            rb = rb.bearer_auth(key);
        }
        rb
    }
}

#[async_trait]
impl ChatProvider for OpenAiCompatProvider {
    async fn chat_stream(
        &self,
        req: &ChatRequest,
        cancel: CancellationToken,
        on_delta: &mut (dyn FnMut(StreamDelta) -> bool + Send),
    ) -> CoreResult<()> {
        let body = serde_json::to_string(req)
            .map_err(|e| CoreError::ai(format!("请求序列化失败: {e}")))?;
        let rb = self
            .attach_auth(self.client.post(self.endpoint("chat/completions")))
            .header("Content-Type", "application/json")
            .body(body);
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(CoreError::Canceled),
            r = rb.send() => r?,
        };
        let status = resp.status();
        if !status.is_success() {
            // 不把响应体带进错误（可能含敏感上下文），只报状态码
            return Err(CoreError::ai(format!("AI 接口返回 HTTP {status}")));
        }
        let mut resp = resp;
        let mut parser = SseParser::new();
        let mut pending: BTreeMap<i64, ToolCall> = BTreeMap::new();
        loop {
            let chunk = tokio::select! {
                _ = cancel.cancelled() => return Err(CoreError::Canceled),
                c = resp.chunk() => c?,
            };
            let Some(bytes) = chunk else {
                break;
            };
            for data in parser.push(&bytes) {
                match parse_chat_delta(&data)? {
                    None => {}
                    Some(message) => {
                        if let Some(text) = message.content {
                            if !text.is_empty() && !on_delta(StreamDelta::Text(text)) {
                                return Ok(());
                            }
                        }
                        if let Some(calls) = message.tool_calls {
                            for call in calls {
                                let index = call.index;
                                pending
                                    .entry(index)
                                    .and_modify(|existing| {
                                        if !call.id.is_empty() {
                                            existing.id = call.id.clone();
                                        }
                                        if !call.function.name.is_empty() {
                                            existing.function.name = call.function.name.clone();
                                        }
                                        existing
                                            .function
                                            .arguments
                                            .push_str(&call.function.arguments);
                                    })
                                    .or_insert(call);
                            }
                        }
                    }
                }
            }
        }
        if !pending.is_empty() {
            let calls: Vec<ToolCall> = pending.into_values().collect();
            if !on_delta(StreamDelta::ToolCalls(calls)) {
                return Ok(());
            }
        }
        let _ = on_delta(StreamDelta::Done);
        Ok(())
    }

    async fn list_models(&self) -> CoreResult<Vec<String>> {
        #[derive(serde::Deserialize)]
        struct Models {
            #[serde(default)]
            data: Vec<ModelEntry>,
        }
        #[derive(serde::Deserialize)]
        struct ModelEntry {
            id: String,
        }
        let rb = self.attach_auth(self.client.get(self.endpoint("models")));
        let resp = rb.send().await?;
        if !resp.status().is_success() {
            return Err(CoreError::ai(format!(
                "获取模型列表失败 HTTP {}",
                resp.status()
            )));
        }
        let models: Models = resp.json().await?;
        Ok(models.data.into_iter().map(|m| m.id).collect())
    }
}
