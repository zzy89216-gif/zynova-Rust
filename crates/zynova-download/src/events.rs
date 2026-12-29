// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 任务状态与事件。

use crate::spec::TaskId;

/// 任务当前状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TaskState {
    Queued,
    Running,
    Paused,
    Retrying,
    Completed,
    Failed,
    Canceled,
}

/// 实时进度快照。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed_bps: f64,
}

/// 引擎广播的下载事件（UI / 通知服务订阅）。
#[derive(Debug, Clone)]
pub enum DownloadEvent {
    Queued {
        id: TaskId,
    },
    Started {
        id: TaskId,
    },
    Progress {
        id: TaskId,
        progress: Progress,
    },
    Retrying {
        id: TaskId,
        attempt: u32,
        reason: String,
    },
    Paused {
        id: TaskId,
    },
    Completed {
        id: TaskId,
    },
    Failed {
        id: TaskId,
        reason: String,
    },
    Canceled {
        id: TaskId,
    },
}
