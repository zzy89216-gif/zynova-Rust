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

// ============================================================================
// M4：版本清单 / 安装 / 实例
// ============================================================================

async fn fetch_text(ctx: &AppContext, url: &str) -> Result<String, String> {
    let resp = ctx
        .http
        .raw()
        .get(url)
        .send()
        .await
        .map_err(|e| format!("请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    resp.text()
        .await
        .map_err(|e| format!("读取响应失败: {e}"))
}

/// 版本清单原始 JSON（含缓存；arg 为 "true" 时强制联网刷新）。
/// 成功直接返回清单 JSON（latest/versions），失败返回 `{"error":"..."}`，
/// 且有缓存时联网失败回退缓存。
pub fn game_manifest(force: bool) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let cache_path = ctx.paths.cache_dir().join("version_manifest.json");
    let cached = std::fs::read_to_string(&cache_path).ok();
    if !force {
        if let Some(text) = &cached {
            let fresh = std::fs::metadata(&cache_path)
                .and_then(|m| m.modified())
                .map(|t| t.elapsed().map(|d| d.as_secs() < 86_400).unwrap_or(false))
                .unwrap_or(false);
            if fresh {
                return text.clone();
            }
        }
    }
    let use_mirror = ctx.config.get().network.use_bmclapi_mirror;
    let url = zynova_game::manifest::manifest_url(use_mirror);
    let fetched = runtime().and_then(|rt| {
        rt.block_on(fetch_text(&ctx, url))
            .map_err(zynova_core::CoreError::network)
    });
    match fetched {
        Ok(text) => {
            if zynova_game::manifest::parse_manifest(&text).is_err() {
                return cached.unwrap_or_else(|| err_json("版本清单解析失败"));
            }
            if let Some(parent) = cache_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&cache_path, &text);
            text
        }
        Err(e) => cached.unwrap_or_else(|| err_json(e)),
    }
}

/// 安装原版版本：清单 → 版本 JSON → 客户端/库/资产任务全部入 Rust 下载引擎。
/// 入参 JSON：`{"version":"1.20.1","gameDir":"/storage/emulated/0/ZyNovaRust"}`
/// （gameDir 缺省用 Rust 路径体系的游戏目录）。
/// 返回 `{"version":"...","tasks":n,"taskIds":[...]}`；任务进度经 download.status 查询。
pub fn game_install(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let version_id = req
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if version_id.is_empty() {
        return err_json("version 不能为空");
    }
    let game_dir = req
        .get("gameDir")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| ctx.paths.games_dir());
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(install_version(&ctx, &version_id, &game_dir)) {
        Ok(ids) => json!({
            "version": version_id,
            "tasks": ids.len(),
            "taskIds": ids.iter().map(ToString::to_string).collect::<Vec<_>>(),
        })
        .to_string(),
        Err(e) => err_json(e),
    }
}

async fn install_version(
    ctx: &AppContext,
    version_id: &str,
    game_dir: &std::path::Path,
) -> Result<Vec<uuid::Uuid>, String> {
    let use_mirror = ctx.config.get().network.use_bmclapi_mirror;
    let manifest_text = game_manifest(false);
    let manifest = zynova_game::manifest::parse_manifest(&manifest_text)
        .map_err(|e| format!("版本清单不可用: {e}"))?;
    let entry = manifest
        .find(version_id)
        .cloned()
        .ok_or_else(|| format!("版本不存在: {version_id}"))?;
    let vjson_url = zynova_game::manifest::mirror_url(&entry.url, use_mirror);
    let text = fetch_text(ctx, &vjson_url).await?;
    let version = zynova_game::version_json::parse_version_json(&text)
        .map_err(|e| e.to_string())?;
    let vdir = game_dir.join("versions").join(version_id);
    std::fs::create_dir_all(&vdir).map_err(|e| e.to_string())?;
    std::fs::write(vdir.join(format!("{version_id}.json")), &text)
        .map_err(|e| e.to_string())?;

    let mut batch: Vec<TaskSpec> = Vec::new();
    if let Some(client) = version
        .downloads
        .as_ref()
        .and_then(|d| d.client.as_ref())
        .filter(|c| !c.url.is_empty())
    {
        let mut spec = TaskSpec::new(
            format!("client {version_id}"),
            zynova_game::manifest::mirror_url(&client.url, use_mirror),
            vdir.join(format!("{version_id}.jar")),
        )
        .with_priority(Priority::High)
        .with_tag("mc-client");
        if let Some(sha1) = &client.sha1 {
            spec = spec.with_sha1(sha1.clone());
        }
        if let Some(size) = client.size.filter(|s| *s > 0) {
            spec = spec.with_size(size);
        }
        batch.push(spec);
    }

    let os = zynova_game::rules::OsContext::current();
    let features = zynova_game::rules::Features::new();
    let resolved = zynova_game::libraries::resolve_libraries(&version, &os, &features)
        .map_err(|e| e.to_string())?;
    batch.extend(zynova_game::libraries::library_tasks(
        &resolved,
        &game_dir.join("libraries"),
        use_mirror,
    ));

    if let Some(ai) = version
        .asset_index
        .as_ref()
        .filter(|a| !a.id.is_empty() && !a.url.is_empty())
    {
        let idx_text = fetch_text(
            ctx,
            &zynova_game::manifest::mirror_url(&ai.url, use_mirror),
        )
        .await?;
        let idx_dir = game_dir.join("assets").join("indexes");
        std::fs::create_dir_all(&idx_dir).map_err(|e| e.to_string())?;
        std::fs::write(idx_dir.join(format!("{}.json", ai.id)), &idx_text)
            .map_err(|e| e.to_string())?;
        let index = zynova_game::assets::parse_asset_index(&idx_text)
            .map_err(|e| e.to_string())?;
        batch.extend(
            zynova_game::assets::asset_tasks(&index, &game_dir.join("assets"), use_mirror)
                .map_err(|e| e.to_string())?,
        );
    }

    Ok(ctx.engine.enqueue_many(batch))
}

fn instance_manager(
    ctx: &AppContext,
    req: &Value,
) -> zynova_game::InstanceManager {
    match req
        .get("gameDir")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(dir) => zynova_game::InstanceManager::new(
            ctx.db.clone(),
            std::path::PathBuf::from(dir).join("instances"),
        ),
        None => ctx.instances.clone(),
    }
}

fn instance_row_json(row: &zynova_storage::InstanceRow) -> Value {
    json!({
        "id": row.id,
        "name": row.name,
        "gameVersion": row.game_version,
        "loader": row.loader,
        "loaderVersion": row.loader_version,
        "javaMajor": row.java_major,
        "createdAt": row.created_at,
        "lastPlayed": row.last_played,
        "notes": row.notes,
    })
}

/// 实例列表。入参 JSON 可带 `gameDir`。返回 `{"instances":[...]}`。
pub fn instance_list(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    match instance_manager(&ctx, &req).list() {
        Ok(rows) => json!({
            "instances": rows.iter().map(instance_row_json).collect::<Vec<_>>()
        })
        .to_string(),
        Err(e) => err_json(e),
    }
}

/// 创建实例。入参：`{"name":"...","gameVersion":"1.20.1","loader":"vanilla","gameDir":"..."}`。
pub fn instance_create(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let name = req.get("name").and_then(Value::as_str).unwrap_or_default();
    let game_version = req
        .get("gameVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if name.is_empty() || game_version.is_empty() {
        return err_json("name 与 gameVersion 不能为空");
    }
    let create = zynova_game::instance::CreateRequest {
        name: name.to_string(),
        game_version: game_version.to_string(),
        loader: req
            .get("loader")
            .and_then(Value::as_str)
            .unwrap_or("vanilla")
            .to_string(),
        loader_version: req
            .get("loaderVersion")
            .and_then(Value::as_str)
            .map(str::to_string),
        java_major: req.get("javaMajor").and_then(Value::as_i64),
        notes: req
            .get("notes")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    };
    let manager = instance_manager(&ctx, &req);
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(manager.create(create)) {
        Ok(row) => json!({ "instance": instance_row_json(&row) }).to_string(),
        Err(e) => err_json(e),
    }
}

/// 删除实例。入参：`{"id":"...","gameDir":"..."}`。返回 `{"ok":true}`。
pub fn instance_delete(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let id = req.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.is_empty() {
        return err_json("id 不能为空");
    }
    let manager = instance_manager(&ctx, &req);
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(manager.delete(id)) {
        Ok(()) => json!({ "ok": true }).to_string(),
        Err(e) => err_json(e),
    }
}

/// 读/写实例配置。入参：`{"id":"...","gameDir":"...","config":{...}|null}`；
/// 带 config 时写入并回读，不带时只读。返回 `{"config":{...}}`。
pub fn instance_config(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let id = req.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.is_empty() {
        return err_json("id 不能为空");
    }
    let manager = instance_manager(&ctx, &req);
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    let result = rt.block_on(async {
        if let Some(cfg_value) = req.get("config").filter(|v| !v.is_null()) {
            let cfg: zynova_game::InstanceConfig =
                serde_json::from_value(cfg_value.clone())
                    .map_err(|e| format!("实例配置非法: {e}"))?;
            manager
                .save_config(id, &cfg)
                .await
                .map_err(|e| e.to_string())?;
        }
        manager.load_config(id).await.map_err(|e| e.to_string())
    });
    match result {
        Ok(cfg) => json!({ "config": cfg }).to_string(),
        Err(e) => err_json(e),
    }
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
