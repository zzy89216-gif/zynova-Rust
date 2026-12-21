//! JNI 桥接 API（M3-M5）：上游 Compose UI 经 Kotlin 桥调用 Rust 服务的入口。
//!
//! 约定：入参/出参一律 JSON 字符串，失败返回 `{"error":"..."}`，
//! Kotlin 侧解析后决定回退上游实现还是报错。业务逻辑全部复用既有 crate，
//! 本模块只做参数转换与状态汇总。

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{json, Value};
use zynova_download::{DownloadEvent, Priority, TaskSpec, TaskState};

use crate::{ensure_services, runtime, AppContext};

/// 已结束任务的终态记录（引擎 list 只含活跃任务，终态靠事件订阅留存）。
#[derive(Debug, Clone)]
struct FinishedTask {
    state: &'static str,
    error: Option<String>,
}

static FINISHED: Mutex<Option<HashMap<String, FinishedTask>>> = Mutex::new(None);

fn record_finished(id: String, state: &'static str, error: Option<String>) {
    let mut slot = FINISHED.lock();
    let map = slot.get_or_insert_with(HashMap::new);
    // 防无限增长：终态记录只为桥接层查结果，保留最近一批即可
    if map.len() > 8192 {
        map.clear();
    }
    map.insert(id, FinishedTask { state, error });
}

/// 订阅下载事件并记录终态（ensure_services 初始化后调用一次）。
pub fn spawn_download_event_recorder(ctx: Arc<AppContext>) {
    let mut rx = ctx.engine.subscribe();
    if let Ok(rt) = runtime() {
        rt.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(DownloadEvent::Completed { id }) => {
                        record_finished(id.to_string(), "completed", None);
                    }
                    Ok(DownloadEvent::Failed { id, reason }) => {
                        record_finished(id.to_string(), "failed", Some(reason));
                    }
                    Ok(DownloadEvent::Canceled { id }) => {
                        record_finished(id.to_string(), "canceled", None);
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
}

fn err_json(msg: impl std::fmt::Display) -> String {
    json!({ "error": msg.to_string() }).to_string()
}

fn state_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "queued",
        TaskState::Running => "running",
        TaskState::Paused => "paused",
        TaskState::Retrying => "retrying",
        TaskState::Completed => "completed",
        TaskState::Failed => "failed",
        TaskState::Canceled => "canceled",
    }
}

// ============================================================================
// M3：下载引擎
// ============================================================================

/// 入队一个下载任务。入参 JSON：
/// `{"name":"...","urls":["..."],"dest":"/abs/path","sha1":"...","size":123,"tag":"..."}`
/// 返回 `{"id":"<uuid>"}` 或 `{"error":"..."}`。
pub fn download_enqueue(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let urls: Vec<String> = req
        .get("urls")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|u| u.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let dest = req.get("dest").and_then(Value::as_str).unwrap_or_default();
    if urls.is_empty() || dest.is_empty() {
        return err_json("urls 与 dest 不能为空");
    }
    let name = req
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            std::path::Path::new(dest)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "download".to_string())
        });
    let mut spec = TaskSpec::new(name, urls[0].clone(), dest).with_sources(urls);
    if let Some(sha1) = req.get("sha1").and_then(Value::as_str) {
        if !sha1.is_empty() {
            spec = spec.with_sha1(sha1);
        }
    }
    if let Some(size) = req.get("size").and_then(Value::as_u64) {
        if size > 0 {
            spec = spec.with_size(size);
        }
    }
    if let Some(tag) = req.get("tag").and_then(Value::as_str) {
        spec = spec.with_tag(tag);
    }
    spec = spec.with_priority(Priority::Normal);
    let id = ctx.engine.enqueue(spec);
    json!({ "id": id.to_string() }).to_string()
}

/// 查询单个任务状态。返回
/// `{"state":"running|queued|paused|completed|failed|canceled|unknown","downloaded":n,"total":n|null,"speed":f,"error":"..."|null}`。
pub fn download_status(id: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    for task in ctx.engine.list() {
        if task.id.to_string() == id {
            return json!({
                "state": state_name(task.state),
                "downloaded": task.downloaded,
                "total": task.total,
                "speed": task.speed_bps,
                "error": Value::Null,
            })
            .to_string();
        }
    }
    let finished = FINISHED
        .lock()
        .as_ref()
        .and_then(|map| map.get(id).cloned());
    match finished {
        Some(f) => json!({
            "state": f.state,
            "downloaded": 0,
            "total": Value::Null,
            "speed": 0.0,
            "error": f.error,
        })
        .to_string(),
        None => json!({
            "state": "unknown",
            "downloaded": 0,
            "total": Value::Null,
            "speed": 0.0,
            "error": Value::Null,
        })
        .to_string(),
    }
}

/// 活跃任务快照（下载页 UI 用）。返回 `{"tasks":[...],"total":n,"running":n}`。
pub fn download_snapshot(limit: usize) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let snap = ctx.engine.snapshot(limit.max(1));
    let tasks: Vec<Value> = snap
        .tasks
        .iter()
        .map(|t| {
            json!({
                "id": t.id.to_string(),
                "name": t.name,
                "state": state_name(t.state),
                "downloaded": t.downloaded,
                "total": t.total,
                "speed": t.speed_bps,
            })
        })
        .collect();
    json!({
        "tasks": tasks,
        "total": snap.total,
        "running": snap.running,
        "maxSpeed": snap.max_speed_bps,
    })
    .to_string()
}

/// 取消任务。返回 `{"ok":true|false}`。
pub fn download_cancel(id: &str) -> String {
    download_control(id, "cancel")
}

/// 暂停任务。返回 `{"ok":true|false}`。
pub fn download_pause(id: &str) -> String {
    download_control(id, "pause")
}

/// 恢复任务。返回 `{"ok":true|false}`。
pub fn download_resume(id: &str) -> String {
    download_control(id, "resume")
}

fn download_control(id: &str, action: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let Ok(uuid) = id.parse::<uuid::Uuid>() else {
        return err_json("任务 id 非法");
    };
    let ok = match action {
        "cancel" => ctx.engine.cancel(uuid),
        "pause" => ctx.engine.pause(uuid),
        "resume" => ctx.engine.resume(uuid),
        _ => false,
    };
    json!({ "ok": ok }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enqueue_rejects_bad_request() {
        // ensure_services 在测试环境可能成功初始化（临时目录），
        // 这里只验证非法请求被拒绝且返回 error 字段。
        let out = download_enqueue("{}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(v.get("error").is_some(), "应返回 error，实际: {out}");
        let out = download_enqueue("not json");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(v.get("error").is_some());
    }

    #[test]
    fn status_unknown_id() {
        let out = download_status("00000000-0000-0000-0000-000000000000");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["state"], "unknown");
    }
}
