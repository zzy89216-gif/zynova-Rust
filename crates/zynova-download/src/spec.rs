// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 下载任务描述。

use std::path::PathBuf;

/// 任务 ID。
pub type TaskId = uuid::Uuid;

/// 任务优先级。数值序即优先序：`Critical` 最先出队。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Priority {
    Low,
    Normal,
    High,
    Critical,
}

/// 一个下载任务的完整描述。
///
/// `sources` 为候选源列表（可含镜像），下载时按主机健康度动态择优。
#[derive(Debug, Clone)]
pub struct TaskSpec {
    pub id: TaskId,
    pub name: String,
    pub sources: Vec<String>,
    pub dest: PathBuf,
    pub expected_size: Option<u64>,
    pub sha1: Option<String>,
    pub priority: Priority,
    /// 分组标签（如 "mc-assets"、"mods"），便于按组统计与批量操作。
    pub tag: Option<String>,
}

impl TaskSpec {
    /// 创建任务（自动生成 ID，优先级 Normal）。
    pub fn new(
        name: impl Into<String>,
        source: impl Into<String>,
        dest: impl Into<PathBuf>,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            name: name.into(),
            sources: vec![source.into()],
            dest: dest.into(),
            expected_size: None,
            sha1: None,
            priority: Priority::Normal,
            tag: None,
        }
    }

    /// 覆盖候选源列表。
    pub fn with_sources(mut self, urls: Vec<String>) -> Self {
        self.sources = urls;
        self
    }

    /// 追加一个候选源（镜像）。
    pub fn add_source(&mut self, url: impl Into<String>) {
        self.sources.push(url.into());
    }

    /// 设置期望的 SHA-1（用于完整性校验）。
    pub fn with_sha1(mut self, sha1: impl Into<String>) -> Self {
        self.sha1 = Some(sha1.into());
        self
    }

    /// 设置期望大小（用于磁盘预检与进度显示）。
    pub fn with_size(mut self, size: u64) -> Self {
        self.expected_size = Some(size);
        self
    }

    /// 设置优先级。
    pub fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    /// 设置分组标签。
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = Some(tag.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_and_priority_order() {
        let a = TaskSpec::new("a", "https://x/a", "/tmp/a").with_priority(Priority::Low);
        let b = TaskSpec::new("b", "https://x/b", "/tmp/b").with_priority(Priority::Critical);
        assert!(b.priority > a.priority);
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn add_source_extends_list() {
        let mut s = TaskSpec::new("a", "https://x/a", "/tmp/a");
        s.add_source("https://mirror/a");
        assert_eq!(s.sources.len(), 2);
    }
}
