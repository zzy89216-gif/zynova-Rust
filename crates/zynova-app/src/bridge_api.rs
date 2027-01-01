// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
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
        // 服务未就绪时任务必然不存在，按 unknown 返回（Kotlin 侧据此回退）
        Err(_) => {
            return json!({
                "state": "unknown",
                "downloaded": 0,
                "total": Value::Null,
                "speed": 0.0,
                "error": Value::Null,
            })
            .to_string()
        }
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
    resp.text().await.map_err(|e| format!("读取响应失败: {e}"))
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

/// 启动引擎接缝：从版本库坐标列表探测 LWJGL 版本（Rust 自有实现）。
/// 入参 JSON：`{"libraries":["org.lwjgl:lwjgl:3.3.3", ...]}`
/// 返回 `{"version":333,"dir":"3.3.3"}`；纯计算，不依赖服务层，
/// Kotlin 侧失败时回退 vendored Kotlin 实现。
pub fn game_lwjgl_version(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let names: Vec<&str> = req
        .get("libraries")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let version = zynova_game::launch::detect_lwjgl_version(names);
    json!({
        "version": version,
        "dir": zynova_game::launch::lwjgl_version_dir(version),
    })
    .to_string()
}

/// 启动/下载接缝：库坐标 -> 本地路径（Rust 自有实现）。
/// 入参 JSON：`{"original":"org.lwjgl:lwjgl:3.3.3","baseFolder":"/data/.minecraft"}`
/// （baseFolder 可缺省/null）。返回 `{"path":"..."}`；无法处理
/// （坐标非法/OptiFine 特殊库）返回 `{"path":null}`，Kotlin 回退 vendored。
pub fn game_library_path(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let original = req.get("original").and_then(Value::as_str).unwrap_or("");
    let base = req.get("baseFolder").and_then(Value::as_str);
    json!({ "path": zynova_game::launch::library_path(original, base) }).to_string()
}

/// 版本解析接缝：语义版本比较（Rust 自有实现）。
/// 入参 JSON：`{"a":"0.15.11","b":"0.15.11"}`，返回 `{"cmp":-1|0|1}`；
/// 纯计算，Kotlin 侧失败时回退 vendored 实现。
pub fn game_compare_semantic_version(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let a = req.get("a").and_then(Value::as_str).unwrap_or("");
    let b = req.get("b").and_then(Value::as_str).unwrap_or("");
    json!({ "cmp": zynova_game::launch::compare_semantic_version(a, b) }).to_string()
}

/// LWJGL jar 排序权重（启动引擎接缝）。入参 `{"name":"...","versionDir":"3.3.3"}`，
/// 返回 `{"order":n}`。纯计算，不依赖服务初始化。
pub fn game_lwjgl_jar_order(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let name = req.get("name").and_then(Value::as_str).unwrap_or("");
    let version_dir = req.get("versionDir").and_then(Value::as_str).unwrap_or("");
    json!({ "order": zynova_game::launch::lwjgl_jar_order(name, version_dir) }).to_string()
}

/// JRE 主版本解析（启动引擎接缝）。入参 `{"version":"1.8.0_402"}`，
/// 返回 `{"major":8}`。纯计算，不依赖服务初始化。
pub fn game_java_major_version(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let version = req.get("version").and_then(Value::as_str).unwrap_or("");
    json!({ "major": zynova_game::launch::java_major_version(version) }).to_string()
}

/// 启动参数拆分（启动引擎接缝）。入参 `{"arg":"-Xmx2G  -Xms512M"}`，
/// 返回 `{"args":[...]}`。纯计算，不依赖服务初始化。
pub fn game_split_launch_args(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let arg = req.get("arg").and_then(Value::as_str).unwrap_or("");
    json!({ "args": zynova_game::launch::split_launch_args(arg) }).to_string()
}

/// module path 解析（启动引擎接缝）。入参 `{"args":[...]}`，返回 `{"paths":[...]}`。
pub fn game_module_path(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let args: Vec<String> = req
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    json!({ "paths": zynova_game::launch::module_path_entries(&args) }).to_string()
}

/// Base64 intrinsic 判定（启动引擎接缝）。
pub fn game_base64_intrinsics(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let arch = req.get("arch").and_then(Value::as_str);
    let java = req.get("javaVersion").and_then(Value::as_i64).unwrap_or(0) as i32;
    let version = req.get("versionString").and_then(Value::as_str);
    json!({ "disable": zynova_game::launch::should_disable_base64_intrinsics(arch, java, version) })
        .to_string()
}

/// options.txt 解析（启动引擎接缝）。入参 `{"text":"..."}`，返回 `{"options":{...}}`。
pub fn game_parse_mc_options(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let text = req.get("text").and_then(Value::as_str).unwrap_or("");
    let map: serde_json::Map<String, Value> = zynova_game::launch::parse_mc_options(text)
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    json!({ "options": map }).to_string()
}

/// module-info.class 模块名解析（启动引擎接缝）。
/// 入参 `{"bytes":[0..255,...]}`，返回 `{"name":"..."|null}`；
/// null 表示解析不出，Kotlin 侧回退原 vendored 逻辑。
pub fn game_module_name(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let bytes: Vec<u8> = req
        .get("bytes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_u64)
                .map(|n| n as u8)
                .collect()
        })
        .unwrap_or_default();
    json!({ "name": zynova_game::launch::module_name_from_class(&bytes) }).to_string()
}

/// 启动参数 `${}` 占位符替换（启动引擎接缝）。
/// 入参 `{"args":[...],"pairs":[[键,值],...]}`（键值对保序），
/// 返回 `{"args":[...]}`。
pub fn game_insert_json_values(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let args: Vec<String> = req
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let pairs: Vec<(String, String)> = req
        .get("pairs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    Some((
                        p.first()?.as_str()?.to_string(),
                        p.get(1)?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "args": zynova_game::launch::insert_json_values(&args, &pairs) }).to_string()
}

/// 带引号参数拆分（启动引擎接缝）。
/// 入参 `{"text":"...","delimiter":" "}`（delimiter 缺省为空格，
/// 空格表示按任意空白拆分），返回 `{"args":[...]}`。
pub fn game_split_preserving_quotes(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let text = req.get("text").and_then(Value::as_str).unwrap_or("");
    let delimiter = req
        .get("delimiter")
        .and_then(Value::as_str)
        .and_then(|s| s.chars().next())
        .unwrap_or(' ');
    json!({ "args": zynova_game::launch::split_preserving_quotes(text, delimiter) }).to_string()
}

fn req_text(request_json: &str) -> Result<String, String> {
    let req: Value =
        serde_json::from_str(request_json).map_err(|e| format!("请求 JSON 非法: {e}"))?;
    Ok(req
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}
/// tokenize（接缝）。入参 {"text":"...","pairs":[[k,v]]}
pub fn game_tokenize(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let text = req.get("text").and_then(Value::as_str).unwrap_or("");
    let pairs: Vec<(String, String)> = req
        .get("pairs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    Some((
                        p.first()?.as_str()?.to_string(),
                        p.get(1)?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    json!({"args":zynova_game::launch::tokenize(text,&pairs)}).to_string()
}
pub fn game_decode_unicode(request_json: &str) -> String {
    match req_text(request_json) {
        Ok(t) => json!({"text":zynova_game::launch::decode_unicode(&t)}).to_string(),
        Err(e) => err_json(e),
    }
}
pub fn game_strip_color_codes(request_json: &str) -> String {
    match req_text(request_json) {
        Ok(t) => json!({"text":zynova_game::launch::strip_color_codes(&t)}).to_string(),
        Err(e) => err_json(e),
    }
}
/// extractUntilCharacter（接缝）。入参 {"text":"...","whatFor":"...","terminator":"\""}
/// 找不到返回 {"text":null}，调用方回退 vendored 逻辑得到同样的 null。
pub fn game_extract_until_character(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let text = req.get("text").and_then(Value::as_str).unwrap_or("");
    let what_for = req.get("whatFor").and_then(Value::as_str).unwrap_or("");
    let terminator = req
        .get("terminator")
        .and_then(Value::as_str)
        .and_then(|s| s.chars().next());
    match terminator {
        Some(t) => json!({"text": zynova_game::launch::extract_until_character(text, what_for, t)})
            .to_string(),
        None => err_json("terminator 缺失".to_string()),
    }
}
pub fn game_contains_chinese(request_json: &str) -> String {
    match req_text(request_json) {
        Ok(t) => json!({"contains": zynova_game::launch::contains_chinese(&t)}).to_string(),
        Err(e) => err_json(e),
    }
}
/// LevCalculator.calc（接缝）。入参 {"a":"...","b":"..."}
pub fn game_levenshtein(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let a = req.get("a").and_then(Value::as_str).unwrap_or("");
    let b = req.get("b").and_then(Value::as_str).unwrap_or("");
    json!({"distance": zynova_game::launch::levenshtein(a, b)}).to_string()
}
/// ForgeBuildVersion.parse（加载器安装接缝）。入参 {"text":"47.2.0"}
pub fn game_forge_build_version(request_json: &str) -> String {
    match req_text(request_json) {
        Ok(t) => json!({"text": zynova_game::launch::forge_build_version(&t)}).to_string(),
        Err(e) => err_json(e),
    }
}
/// NeoForgeVersion 解析（加载器安装接缝）。
/// 入参 {"text":"21.1.65","isLegacyForge":false}，返回 {"args":[build,name,inherit,baseUrl]}
pub fn game_neoforge_version_info(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let text = req.get("text").and_then(Value::as_str).unwrap_or("");
    let is_legacy = req
        .get("isLegacyForge")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    json!({"args": zynova_game::launch::neoforge_version_info(text, is_legacy)}).to_string()
}
/// FabricLike profile JSON 地址（加载器安装接缝）。
pub fn game_fabric_like_profile_url(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let get = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("");
    json!({"text": zynova_game::launch::fabric_like_profile_url(
        get("loaderUrl"),
        get("inherit"),
        get("version")
    )})
    .to_string()
}
/// Forge 安装器下载地址（加载器安装接缝）。
pub fn game_forge_installer_url(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let get = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("");
    json!({"text": zynova_game::launch::forge_installer_url(
        get("baseUrl"),
        get("inherit"),
        get("fileVersion"),
        get("category"),
        get("fileExtension")
    )})
    .to_string()
}
/// Forge 安装 token 替换（加载器安装接缝）。入参 {"text":"...","pairs":[[k,v]]}
/// 非法模式返回 {"text":null}，调用方回退 vendored 抛同样的错。
pub fn game_forge_replace_tokens(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let text = req.get("text").and_then(Value::as_str).unwrap_or("");
    let pairs: Vec<(String, String)> = req
        .get("pairs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    Some((
                        p.first()?.as_str()?.to_string(),
                        p.get(1)?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    json!({"text": zynova_game::launch::forge_replace_tokens(&pairs, text)}).to_string()
}

/// Forge 版本分支解析（加载器安装接缝）。
/// 入参 {"version":"...","branch":"..."|null,"inherit":"..."}，抛错情形返回 {"text":null}。
pub fn game_forge_version_build(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let get = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("");
    json!({"text": zynova_game::launch::forge_version_build(
        get("version"),
        req.get("branch").and_then(Value::as_str),
        get("inherit")
    )})
    .to_string()
}
/// Forge 首选文件选择（加载器安装接缝）。
/// 入参 {"files":[[category,format,hash|null]]}，返回 {"hash":...,"category":"..."}
pub fn game_forge_preferred_file(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let files: Vec<(String, String, Option<String>)> = req
        .get("files")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    let f = f.as_array()?;
                    Some((
                        f.first()?.as_str()?.to_string(),
                        f.get(1)?.as_str()?.to_string(),
                        f.get(2).and_then(Value::as_str).map(str::to_string),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let (hash, category) = zynova_game::launch::forge_preferred_file(&files);
    json!({"hash": hash, "category": category}).to_string()
}
/// NeoForge 无效版本判定（加载器安装接缝）。入参 {"text":"47.1.82"}
pub fn game_neoforge_version_invalid(request_json: &str) -> String {
    match req_text(request_json) {
        Ok(t) => json!({"invalid": zynova_game::launch::neoforge_version_invalid(&t)}).to_string(),
        Err(e) => err_json(e),
    }
}
/// OptiFine 真实版本名（加载器安装接缝）。入参 {"displayName":"...","inherit":"..."}
pub fn game_optifine_real_version(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let get = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("");
    json!({"text": zynova_game::launch::optifine_real_version(get("displayName"), get("inherit"))})
        .to_string()
}
/// Forge 官网 HTML MD5 提取（加载器安装接缝）。入参 {"html":"...","marker":"installer.jar"}
pub fn game_forge_html_md5(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let get = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("");
    json!({"text": zynova_game::launch::forge_html_md5(get("html"), get("marker"))}).to_string()
}

/// Cleanroom 安装器链接（加载器安装接缝）。入参 {"text":"0.4.2"}
pub fn game_cleanroom_installer_url(request_json: &str) -> String {
    match req_text(request_json) {
        Ok(t) => json!({"text": zynova_game::launch::cleanroom_installer_url(&t)}).to_string(),
        Err(e) => err_json(e),
    }
}
/// OptiFine 官网名称解析（加载器安装接缝）。
/// 入参 {"jar":"...","date":"...","forge":"..."}，
/// 返回 {"items":[display,file,version,inherit,date,forge|null,"true"|"false"]}
pub fn game_optifine_official_names(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let get = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("");
    let (display, file, version, inherit, date, forge, preview) =
        zynova_game::launch::optifine_official_names(get("jar"), get("date"), get("forge"));
    json!({"items": [display, file, version, inherit, date, forge, preview.to_string()]})
        .to_string()
}
/// OptiFine BMCLAPI 名称解析（加载器安装接缝）。
/// 入参 {"mcVersion":"...","type":"...","patch":"...","forge":"..."|null}，
/// 返回 {"items":[display,version,forge|null,"true"|"false"]}
pub fn game_optifine_bmcl_names(request_json: &str) -> String {
    let req: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("请求 JSON 非法: {e}")),
    };
    let get = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("");
    let (display, version, forge, preview) = zynova_game::launch::optifine_bmcl_names(
        get("mcVersion"),
        get("type"),
        get("patch"),
        req.get("forge").and_then(Value::as_str),
    );
    json!({"items": [display, version, forge, preview.to_string()]}).to_string()
}
/// OptiFine adloadx 下载链接提取（加载器安装接缝）。入参 {"text":"<html>"}
pub fn game_optifine_download_url(request_json: &str) -> String {
    match req_text(request_json) {
        Ok(t) => json!({"text": zynova_game::launch::optifine_download_url(&t)}).to_string(),
        Err(e) => err_json(e),
    }
}
/// Forge HTML 版本元信息（加载器安装接缝）。入参 {"text":"<html>"}，
/// 返回 {"items":[name,branch|null,time,"true"|"false"]} 或 {"items":null}
pub fn game_forge_html_version_meta(request_json: &str) -> String {
    match req_text(request_json) {
        Ok(t) => {
            let items = zynova_game::launch::forge_html_version_meta(&t).map(
                |(name, branch, time, recommended)| {
                    json!([name, branch, time, recommended.to_string()])
                },
            );
            json!({"items": items}).to_string()
        }
        Err(e) => err_json(e),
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
    let version =
        zynova_game::version_json::parse_version_json(&text).map_err(|e| e.to_string())?;
    let vdir = game_dir.join("versions").join(version_id);
    std::fs::create_dir_all(&vdir).map_err(|e| e.to_string())?;
    std::fs::write(vdir.join(format!("{version_id}.json")), &text).map_err(|e| e.to_string())?;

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
        let idx_text =
            fetch_text(ctx, &zynova_game::manifest::mirror_url(&ai.url, use_mirror)).await?;
        let idx_dir = game_dir.join("assets").join("indexes");
        std::fs::create_dir_all(&idx_dir).map_err(|e| e.to_string())?;
        std::fs::write(idx_dir.join(format!("{}.json", ai.id)), &idx_text)
            .map_err(|e| e.to_string())?;
        let index = zynova_game::assets::parse_asset_index(&idx_text).map_err(|e| e.to_string())?;
        batch.extend(
            zynova_game::assets::asset_tasks(&index, &game_dir.join("assets"), use_mirror)
                .map_err(|e| e.to_string())?,
        );
    }

    Ok(ctx.engine.enqueue_many(batch))
}

fn instance_manager(ctx: &AppContext, req: &Value) -> zynova_game::InstanceManager {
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
            let cfg: zynova_game::InstanceConfig = serde_json::from_value(cfg_value.clone())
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

// ============================================================================
// M5：账号 + 资源搜索
// ============================================================================

fn account_row_json(row: &zynova_storage::AccountRow) -> Value {
    json!({
        "id": row.id,
        "kind": row.kind,
        "username": row.username,
        "uuid": row.uuid,
    })
}

/// 账号列表 + 当前账号 id。返回 `{"accounts":[...],"currentId":"..."|null}`。
pub fn account_list() -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let accounts = match ctx.accounts.list_accounts() {
        Ok(rows) => rows,
        Err(e) => return err_json(e),
    };
    let current_id = ctx
        .accounts
        .current_account()
        .ok()
        .flatten()
        .map(|row| row.id);
    json!({
        "accounts": accounts.iter().map(account_row_json).collect::<Vec<_>>(),
        "currentId": current_id,
    })
    .to_string()
}

/// 添加离线账号。入参：`{"name":"Steve"}`。返回 `{"account":{...}}`。
pub fn account_add_offline(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let name = req.get("name").and_then(Value::as_str).unwrap_or_default();
    if name.trim().is_empty() {
        return err_json("name 不能为空");
    }
    match ctx.accounts.add_offline(name.trim()) {
        Ok(row) => json!({ "account": account_row_json(&row) }).to_string(),
        Err(e) => err_json(e),
    }
}

/// 删除账号。入参：`{"id":"..."}`。返回 `{"ok":true}`。
pub fn account_remove(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let id = req.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.is_empty() {
        return err_json("id 不能为空");
    }
    match ctx.accounts.remove_account(id) {
        Ok(()) => json!({ "ok": true }).to_string(),
        Err(e) => err_json(e),
    }
}

/// 设置当前账号。入参：`{"id":"..."}`。返回 `{"ok":true}`。
pub fn account_set_current(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let id = req.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.is_empty() {
        return err_json("id 不能为空");
    }
    match ctx.accounts.set_current(id) {
        Ok(()) => json!({ "ok": true }).to_string(),
        Err(e) => err_json(e),
    }
}

/// 微软设备码登录第一步：获取设备码。
/// 入参：`{"clientId":"..."}`。返回 userCode/verificationUri/deviceCode/interval/expiresIn。
/// deviceCode 仅供下一步轮询使用，Kotlin 侧不得落盘或记日志。
pub fn account_microsoft_device_code(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let client_id = req
        .get("clientId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if client_id.is_empty() {
        return err_json("clientId 不能为空");
    }
    let auth =
        zynova_auth::microsoft::MicrosoftAuth::new(ctx.http.raw().clone(), client_id.to_string());
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(auth.fetch_device_code()) {
        Ok(device) => json!({
            "userCode": device.user_code,
            "verificationUri": device.verification_uri,
            "deviceCode": device.device_code,
            "interval": device.interval,
            "expiresIn": device.expires_in,
            "message": device.message,
        })
        .to_string(),
        Err(e) => err_json(e),
    }
}

/// 微软设备码登录第二步：轮询令牌并完成 Xbox/Minecraft 登录，账号入 Rust 账号仓。
/// 入参：`{"clientId":"...","deviceCode":"...","interval":5,"expiresIn":900}`。
/// 阻塞轮询（最长 expiresIn 秒），Kotlin 侧须在 IO 线程调用。
pub fn account_microsoft_poll(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let client_id = req
        .get("clientId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let device_code = req
        .get("deviceCode")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if client_id.is_empty() || device_code.is_empty() {
        return err_json("clientId 与 deviceCode 不能为空");
    }
    let device = zynova_auth::microsoft::DeviceCodeResponse {
        device_code: device_code.to_string(),
        user_code: String::new(),
        verification_uri: String::new(),
        expires_in: req.get("expiresIn").and_then(Value::as_u64).unwrap_or(900),
        interval: req.get("interval").and_then(Value::as_u64).unwrap_or(5),
        message: None,
    };
    let auth =
        zynova_auth::microsoft::MicrosoftAuth::new(ctx.http.raw().clone(), client_id.to_string());
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(auth.login_full(&device)) {
        Ok(login) => match ctx.accounts.add_microsoft(&login) {
            Ok(row) => json!({ "account": account_row_json(&row) }).to_string(),
            Err(e) => err_json(e),
        },
        Err(e) => err_json(e),
    }
}

/// 外置验证（authlib/Yggdrasil）登录，账号入 Rust 账号仓。
/// 入参：`{"server":"https://...","username":"...","password":"..."}`。
/// 密码仅用于本次请求，不落盘、不记日志。
pub fn account_authlib_login(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let server = req
        .get("server")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let username = req
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let password = req
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if server.is_empty() || username.is_empty() || password.is_empty() {
        return err_json("server/username/password 不能为空");
    }
    let client = zynova_auth::authlib::AuthlibClient::new(
        ctx.http.raw().clone(),
        server.to_string(),
        ctx.accounts.client_token().to_string(),
    );
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(client.authenticate(username, password)) {
        Ok(result) => match ctx.accounts.add_authlib(client.root(), &result) {
            Ok(row) => json!({ "account": account_row_json(&row) }).to_string(),
            Err(e) => err_json(e),
        },
        Err(e) => err_json(e),
    }
}

/// Modrinth 搜索（带缓存）。
/// 入参：`{"query":"sodium","projectType":"mod","limit":20,"offset":0,"index":"relevance"}`。
/// 返回 `{"hits":[...],"total":n}`。
pub fn resource_search_modrinth(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let mut search = zynova_mods::modrinth::SearchRequest::new(
        req.get("query")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    );
    if let Some(kind) = req
        .get("projectType")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        search = search.with_project_type(kind);
    }
    if let Some(limit) = req.get("limit").and_then(Value::as_u64) {
        search = search.with_limit(limit.min(100) as u32);
    }
    if let Some(offset) = req.get("offset").and_then(Value::as_u64) {
        search = search.with_offset(offset as u32);
    }
    if let Some(index) = req
        .get("index")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        search = search.with_index(index.to_string());
    }
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(ctx.modrinth.search_cached(&ctx.db, &search)) {
        Ok(resp) => {
            serde_json::to_string(&resp).unwrap_or_else(|e| err_json(format!("序列化失败: {e}")))
        }
        Err(e) => err_json(e),
    }
}

/// Modrinth 项目版本列表（带缓存）。
/// 入参：`{"projectId":"...","loaders":["fabric"],"gameVersions":["1.20.1"]}`。
/// 返回 `{"versions":[...]}`。
pub fn resource_modrinth_versions(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let project_id = req
        .get("projectId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if project_id.is_empty() {
        return err_json("projectId 不能为空");
    }
    let string_list = |key: &str| -> Vec<String> {
        req.get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let loaders = string_list("loaders");
    let game_versions = string_list("gameVersions");
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(ctx.modrinth.get_versions_cached(
        Some(&ctx.db),
        project_id,
        &loaders,
        &game_versions,
    )) {
        Ok(versions) => json!({ "versions": versions }).to_string(),
        Err(e) => err_json(e),
    }
}

/// 安装 Modrinth 资源：取指定版本（或最新版）主文件入 Rust 下载引擎。
/// 入参：`{"projectId":"...","versionId":"..."|null,"destDir":"/abs/mods","loaders":[],"gameVersions":[]}`。
/// 返回 `{"taskId":"...","fileName":"..."}`。
pub fn resource_install_modrinth(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let project_id = req
        .get("projectId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let dest_dir = req
        .get("destDir")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if project_id.is_empty() || dest_dir.is_empty() {
        return err_json("projectId 与 destDir 不能为空");
    }
    let string_list = |key: &str| -> Vec<String> {
        req.get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let loaders = string_list("loaders");
    let game_versions = string_list("gameVersions");
    let version_id = req
        .get("versionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    let versions = match rt.block_on(ctx.modrinth.get_versions_cached(
        Some(&ctx.db),
        project_id,
        &loaders,
        &game_versions,
    )) {
        Ok(v) => v,
        Err(e) => return err_json(e),
    };
    let version = match &version_id {
        Some(id) => versions.iter().find(|v| &v.id == id),
        None => versions.first(),
    };
    let Some(version) = version else {
        return err_json("没有符合条件的资源版本");
    };
    let Some(file) = version.primary_file() else {
        return err_json("该资源版本没有可下载文件");
    };
    let file_name = file.filename.clone();
    match file.download_task(std::path::Path::new(dest_dir)) {
        Ok(spec) => {
            let id = ctx.engine.enqueue(spec);
            json!({ "taskId": id.to_string(), "fileName": file_name }).to_string()
        }
        Err(e) => err_json(e),
    }
}

/// CurseForge 搜索（带缓存；需已配置 API Key）。
/// 入参：`{"query":"jei","classId":6}`。返回搜索响应 JSON。
pub fn resource_search_curseforge(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let query = req
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let class_id = req.get("classId").and_then(Value::as_u64).map(|v| v as u32);
    let client = ctx.curseforge.lock().clone();
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    match rt.block_on(client.search_cached(
        &ctx.db,
        class_id,
        &query,
        zynova_mods::curseforge::CfSort::Popularity,
    )) {
        Ok(resp) => {
            serde_json::to_string(&resp).unwrap_or_else(|e| err_json(format!("序列化失败: {e}")))
        }
        Err(e) => err_json(e),
    }
}

/// 安装 CurseForge 资源：取某游戏版本下最新文件入 Rust 下载引擎。
/// 入参：`{"modId":123,"gameVersion":"1.20.1","destDir":"/abs/mods"}`。
/// 返回 `{"taskId":"...","fileName":"..."}`。
pub fn resource_install_curseforge(request_json: &str) -> String {
    let ctx = match ensure_services() {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };
    let req: Value = serde_json::from_str(request_json).unwrap_or_else(|_| json!({}));
    let mod_id = req.get("modId").and_then(Value::as_u64).unwrap_or(0);
    let game_version = req
        .get("gameVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let dest_dir = req
        .get("destDir")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if mod_id == 0 || game_version.is_empty() || dest_dir.is_empty() {
        return err_json("modId/gameVersion/destDir 不能为空");
    }
    let client = ctx.curseforge.lock().clone();
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return err_json(e),
    };
    let file = match rt.block_on(client.get_latest_file(mod_id, game_version, None)) {
        Ok(f) => f,
        Err(e) => return err_json(e),
    };
    let file_name = file.disk_filename();
    match file.download_task(mod_id, std::path::Path::new(dest_dir)) {
        Ok(spec) => {
            let id = ctx.engine.enqueue(spec);
            json!({ "taskId": id.to_string(), "fileName": file_name }).to_string()
        }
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
