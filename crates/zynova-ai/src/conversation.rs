// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 会话持久化：包装 zynova-storage 的会话/消息表。

use std::sync::Arc;

use zynova_core::{now_millis, CoreResult};
use zynova_storage::{ConversationRow, Database, MessageRow};

use crate::protocol::ChatMessage;

/// 会话存取。
pub struct ConversationStore {
    db: Arc<Database>,
}

impl ConversationStore {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    /// 新建会话，返回 id。
    pub fn create(&self, title: &str) -> CoreResult<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_millis();
        self.db.create_conversation(&ConversationRow {
            id: id.clone(),
            title: title.to_string(),
            created_at: now,
            updated_at: now,
        })?;
        Ok(id)
    }

    /// 追加一条消息。
    pub fn append(
        &self,
        conversation_id: &str,
        role: &str,
        content: &str,
        tool_name: Option<&str>,
    ) -> CoreResult<i64> {
        self.db.append_message(&MessageRow {
            id: 0,
            conversation_id: conversation_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            tool_name: tool_name.map(str::to_string),
            created_at: now_millis(),
        })
    }

    /// 取窗口化历史：保留开头 system 消息，尾部截取 `limit` 条非 system 消息。
    pub fn history_window(
        &self,
        conversation_id: &str,
        limit: usize,
    ) -> CoreResult<Vec<ChatMessage>> {
        let all = self.db.list_messages(conversation_id)?;
        let systems: Vec<&MessageRow> = all.iter().filter(|m| m.role == "system").collect();
        let rest: Vec<&MessageRow> = all.iter().filter(|m| m.role != "system").collect();
        let start = rest.len().saturating_sub(limit);
        let mut out: Vec<ChatMessage> = systems
            .into_iter()
            .map(|m| ChatMessage {
                role: m.role.clone(),
                content: Some(m.content.clone()),
                tool_calls: None,
                tool_call_id: None,
            })
            .collect();
        for m in &rest[start..] {
            out.push(ChatMessage {
                role: m.role.clone(),
                content: Some(m.content.clone()),
                tool_calls: None,
                // tool 消息的 id 以工具名近似携带（OpenAI 协议要求 id，历史重放场景可接受）
                tool_call_id: m.tool_name.clone(),
            });
        }
        Ok(out)
    }

    /// 列出全部会话。
    pub fn list(&self) -> CoreResult<Vec<ConversationRow>> {
        self.db.list_conversations()
    }

    /// 删除会话及其消息。
    pub fn delete(&self, id: &str) -> CoreResult<()> {
        self.db.delete_conversation(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> ConversationStore {
        let db = Arc::new(Database::open_in_memory().unwrap());
        ConversationStore::new(db)
    }

    #[test]
    fn create_append_window() {
        let s = store();
        let id = s.create("测试会话").unwrap();
        s.append(&id, "system", "你是助手", None).unwrap();
        for i in 0..5 {
            s.append(&id, "user", &format!("消息{i}"), None).unwrap();
        }
        let window = s.history_window(&id, 3).unwrap();
        // system 保留 + 尾部 3 条
        assert_eq!(window.len(), 4);
        assert_eq!(window[0].role, "system");
        assert_eq!(window[3].content.as_deref(), Some("消息4"));
    }

    #[test]
    fn delete_removes_messages() {
        let s = store();
        let id = s.create("待删除").unwrap();
        s.append(&id, "user", "hi", None).unwrap();
        assert_eq!(s.list().unwrap().len(), 1);
        s.delete(&id).unwrap();
        assert!(s.list().unwrap().is_empty());
        assert!(s.history_window(&id, 10).unwrap().is_empty());
    }
}
