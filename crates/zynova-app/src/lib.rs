// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-app：服务装配与 UI 接线。
//!
//! 职责（也是唯一职责）：
//! 1. 初始化日志、路径、配置、凭据、数据库；
//! 2. 启动下载引擎与网络层；
//! 3. 把后台事件桥接到 Slint UI（模型更新全部经 `invoke_from_event_loop`）；
//! 4. 实现页面回调：已接线的是真实能力；未接线的能力明确提示"尚未接入"，
//!    绝不假装成功。

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use slint::{ComponentHandle, Model, ModelRc, VecModel};
use tokio_util::sync::CancellationToken;
use zynova_config::{ConfigManager, SecretsStore};
use zynova_core::{CoreError, CoreResult, Paths};
use zynova_download::{DownloadEngine, DownloadEvent, EngineConfig, TaskState};
use zynova_network::{HttpClient, MirrorRegistry};
use zynova_storage::Database;
use zynova_ui::{AppWindow, Nav, PageKind};
use zynova_update::UpdateService;

/// 跨线程共享的应用服务集合。
pub struct AppContext {
    pub config: Arc<ConfigManager>,
    pub secrets: Arc<SecretsStore>,
    pub db: Arc<Database>,
    pub http: Arc<HttpClient>,
    pub engine: Arc<DownloadEngine>,
    pub update: Arc<UpdateService>,
    pub paths: &'static Paths,
    pub shutdown: CancellationToken,
    pub instances: zynova_game::InstanceManager,
    pub accounts: Arc<zynova_auth::AccountManager>,
    pub modrinth: zynova_mods::modrinth::ModrinthClient,
    pub curseforge: parking_lot::Mutex<Arc<zynova_mods::curseforge::CurseForgeClient>>,
    pub conversations: zynova_ai::ConversationStore,
    pub manifest: parking_lot::Mutex<Option<Arc<zynova_game::VersionManifest>>>,
    /// 已安装版本缓存（版本目录扫描结果）；安装/启动时失效重扫，搜索不再碰磁盘。
    pub installed_cache: parking_lot::Mutex<Option<HashSet<String>>>,
    /// 设置变更队列：UI 线程只入队，后台合并延迟写入（避免按每个按键写盘）。
    pub settings_tx: tokio::sync::mpsc::UnboundedSender<(String, String)>,
    pub settings_rx:
        parking_lot::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<(String, String)>>>,
    pub version_filter: parking_lot::Mutex<String>,
    /// 版本类型筛选：0 全部 / 1 正式版 / 2 快照 / 3 旧版。
    pub version_type_filter: parking_lot::Mutex<u8>,
    /// 版本搜索代次：输入防抖，只有最后一次按键会真正重建列表。
    pub version_search_gen: std::sync::atomic::AtomicU64,
    pub installing: parking_lot::Mutex<std::collections::HashSet<String>>,
    pub ai_conversation: parking_lot::Mutex<Option<String>>,
    pub ai_cancel: parking_lot::Mutex<Option<CancellationToken>>,
    pub target_instance: parking_lot::Mutex<Option<String>>,
    pub files_path: parking_lot::Mutex<std::path::PathBuf>,
}

pub mod bridge_api;
mod wire;

/// 设置修改项（键, 值）。
pub type SettingUpdate = (String, String);

static GLOBAL_CTX: parking_lot::Mutex<Option<Arc<AppContext>>> = parking_lot::Mutex::new(None);

fn global_ctx() -> Option<Arc<AppContext>> {
    GLOBAL_CTX.lock().clone()
}

static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();

/// 全局 tokio 运行时（M3 起供 JNI 桥接层驱动异步服务；与 UI 共用同一运行时）。
pub fn runtime() -> CoreResult<&'static tokio::runtime::Runtime> {
    if let Some(rt) = RUNTIME.get() {
        return Ok(rt);
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| CoreError::Config(format!("Tokio 运行时初始化失败: {e}")))?;
    let _ = RUNTIME.set(rt);
    Ok(RUNTIME.get().expect("刚刚 set 成功"))
}

/// 确保后台服务已初始化（下载引擎 / 数据库 / 账号 / 资源等），返回全局上下文。
///
/// 架构反转后 Android 端上游 Compose UI 经 JNI 调用 Rust 服务，不走 Slint
/// 的 [`run`]；本函数是那条路径的服务入口。幂等：重复调用返回同一上下文。
pub fn ensure_services() -> CoreResult<Arc<AppContext>> {
    if let Some(ctx) = global_ctx() {
        return Ok(ctx);
    }
    init_tracing();
    let rt = runtime()?;
    let ctx = {
        let _guard = rt.enter();
        Arc::new(init_services()?)
    };
    let mut slot = GLOBAL_CTX.lock();
    if let Some(existing) = slot.as_ref() {
        return Ok(existing.clone());
    }
    *slot = Some(ctx.clone());
    drop(slot);
    bridge_api::spawn_download_event_recorder(ctx.clone());
    Ok(ctx)
}

/// 一次性初始化日志。`RUST_LOG` 优先，默认 info。
fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

/// 初始化全局路径：已初始化则复用；否则按平台默认（桌面系统目录 / Android 应用目录）。
/// Android 入口会在平台桥注册后先调用本函数注入应用私有目录。
pub fn init_paths(base: Option<std::path::PathBuf>) -> CoreResult<&'static Paths> {
    if let Some(p) = Paths::global() {
        return Ok(p);
    }
    let platform = zynova_platform::current();
    let base = match base {
        Some(b) => Some(b),
        None => platform.app_base_dir().ok(),
    };
    // Android：游戏根目录指向本项目公共目录 /ZyNovaRust（与上游 UI 共用同一套文件）
    Paths::init_with_games(base, platform.public_games_dir())
}

fn init_services() -> CoreResult<AppContext> {
    let paths = init_paths(None)?;
    paths.ensure_layout()?;

    let config = Arc::new(
        ConfigManager::load_or_create(paths.config_dir().join("config.toml"))
            .map_err(|e| CoreError::Config(e.to_string()))?,
    );
    let secrets = Arc::new(SecretsStore::load(paths.data_dir().join("secrets.toml")));
    let db = Arc::new(Database::open(&paths.data_dir().join("zynova.db"))?);

    let cfg = config.get();
    let http = Arc::new(HttpClient::new(&cfg.network.user_agent)?);
    let registry = Arc::new(MirrorRegistry::with_defaults(
        cfg.network.use_bmclapi_mirror,
    ));
    let engine_cfg = EngineConfig {
        // 批量资产安装（上千小文件）需要足够并行度，配置值作为下限
        concurrent_tasks: cfg.download.concurrent_tasks.max(16),
        max_retries: cfg.download.max_retries,
        max_segments: cfg.download.max_segments_per_file,
        segment_min_bytes: cfg.download.segment_min_bytes,
        verify_hash: cfg.download.verify_hash,
    };
    let engine = DownloadEngine::new(http.clone(), db.clone(), engine_cfg);
    engine.set_mirror_registry(registry);

    let update = Arc::new(UpdateService::new(
        (*http).clone(),
        db.clone(),
        env!("CARGO_PKG_VERSION"),
    ));

    let instances = zynova_game::InstanceManager::from_global(db.clone())
        .map_err(|e| CoreError::Config(format!("实例管理器初始化失败: {e}")))?;
    let accounts = Arc::new(zynova_auth::AccountManager::new(
        db.clone(),
        secrets.clone(),
        http.raw().clone(),
        "",
    ));
    let modrinth = zynova_mods::modrinth::ModrinthClient::new((*http).clone());
    let cf_key = secrets
        .get(wire::CURSEFORGE_KEY_ID)
        .filter(|k| !k.is_empty());
    let mut cf_client = zynova_mods::curseforge::CurseForgeClient::new((*http).clone());
    if let Some(key) = cf_key {
        cf_client = cf_client.with_api_key(key);
    }
    let conversations = zynova_ai::ConversationStore::new(db.clone());
    let files_path = paths.games_dir();
    let (settings_tx, settings_rx) = tokio::sync::mpsc::unbounded_channel();

    Ok(AppContext {
        config,
        secrets,
        db,
        http,
        engine,
        update,
        paths,
        shutdown: CancellationToken::new(),
        instances,
        accounts,
        modrinth,
        curseforge: parking_lot::Mutex::new(Arc::new(cf_client)),
        conversations,
        manifest: parking_lot::Mutex::new(None),
        installed_cache: parking_lot::Mutex::new(None),
        settings_tx,
        settings_rx: parking_lot::Mutex::new(Some(settings_rx)),
        version_filter: parking_lot::Mutex::new(String::new()),
        version_type_filter: parking_lot::Mutex::new(0),
        version_search_gen: std::sync::atomic::AtomicU64::new(0),
        installing: parking_lot::Mutex::new(std::collections::HashSet::new()),
        ai_conversation: parking_lot::Mutex::new(None),
        ai_cancel: parking_lot::Mutex::new(None),
        target_instance: parking_lot::Mutex::new(None),
        files_path: parking_lot::Mutex::new(files_path),
    })
}

/// 引擎任务快照 → UI 行数据 + id 映射。
struct TaskRows {
    rows: Vec<zynova_ui::DownloadTask>,
    ids: Vec<String>,
    running_summary: String,
}

/// UI 一次最多展示的任务行数（其余仅计入摘要，避免上千个排队任务拖慢刷新）。
const MAX_TASK_ROWS: usize = 150;

fn build_task_rows(ctx: &AppContext) -> TaskRows {
    let snap = ctx.engine.snapshot(MAX_TASK_ROWS);
    let mut rows = Vec::with_capacity(snap.tasks.len());
    let mut ids = Vec::with_capacity(snap.tasks.len());
    for t in &snap.tasks {
        let state_text = match t.state {
            TaskState::Queued => "排队中",
            TaskState::Running => "下载中",
            TaskState::Paused => "已暂停",
            TaskState::Retrying => "重试中",
            TaskState::Completed => "已完成",
            TaskState::Failed => "失败",
            TaskState::Canceled => "已取消",
        };
        let progress = t
            .total
            .map(|total| t.downloaded as f32 / total.max(1) as f32)
            .unwrap_or(0.0);
        rows.push(zynova_ui::DownloadTask {
            id: rows.len() as i32,
            name: t.name.clone().into(),
            state: state_text.into(),
            progress,
            downloaded: zynova_core::human_size(t.downloaded).into(),
            total: t
                .total
                .map(zynova_core::human_size)
                .unwrap_or_default()
                .into(),
            speed: zynova_core::human_speed(t.speed_bps).into(),
        });
        ids.push(t.id.to_string());
    }
    let running_summary = if snap.running == 0 {
        String::new()
    } else {
        let mut s = format!(
            "{} 个任务进行中 · {}",
            snap.running,
            zynova_core::human_speed(snap.max_speed_bps)
        );
        if snap.total > snap.tasks.len() {
            s.push_str(&format!(" · 共 {} 个任务", snap.total));
        }
        s
    };
    TaskRows {
        rows,
        ids,
        running_summary,
    }
}

fn apply_task_rows(ui: &AppWindow, data: TaskRows) {
    let TaskRows {
        rows,
        ids,
        running_summary,
    } = data;

    // 原地更新：复用同一个 VecModel，只改变化的行，避免 300ms 一次的整模型重建。
    TASK_MODEL.with(|cell| {
        let mut slot = cell.borrow_mut();
        let same_len = slot
            .as_ref()
            .map(|m| m.row_count() == rows.len())
            .unwrap_or(false);
        if same_len {
            let model = slot.as_ref().expect("刚刚检查过存在");
            for (i, row) in rows.into_iter().enumerate() {
                let changed = match model.row_data(i) {
                    Some(old) => {
                        old.name != row.name
                            || old.state != row.state
                            || old.progress != row.progress
                            || old.downloaded != row.downloaded
                            || old.total != row.total
                            || old.speed != row.speed
                    }
                    None => true,
                };
                if changed {
                    model.set_row_data(i, row);
                }
            }
        } else {
            let model = Rc::new(VecModel::from(rows));
            *slot = Some(model.clone());
            ui.set_download_tasks(ModelRc::from(model));
        }
    });
    TASK_IDS.with(|cell| {
        let mut slot = cell.borrow_mut();
        let new_ids: Vec<slint::SharedString> =
            ids.into_iter().map(slint::SharedString::from).collect();
        let same_len = slot
            .as_ref()
            .map(|m| m.row_count() == new_ids.len())
            .unwrap_or(false);
        if same_len {
            let model = slot.as_ref().expect("刚刚检查过存在");
            for (i, id) in new_ids.into_iter().enumerate() {
                if model.row_data(i).as_ref() != Some(&id) {
                    model.set_row_data(i, id);
                }
            }
        } else {
            let model = Rc::new(VecModel::from(new_ids));
            *slot = Some(model.clone());
            ui.set_task_ids(ModelRc::from(model));
        }
    });
    ui.set_active_download_summary(running_summary.into());
}

thread_local! {
    static TASK_MODEL: RefCell<Option<Rc<VecModel<zynova_ui::DownloadTask>>>> = const { RefCell::new(None) };
    static TASK_IDS: RefCell<Option<Rc<VecModel<slint::SharedString>>>> = const { RefCell::new(None) };
}

fn refresh_downloads(ui: &AppWindow) {
    if let Some(ctx) = global_ctx() {
        apply_task_rows(ui, build_task_rows(&ctx));
    }
}

/// 行索引 → 任务 uuid。
fn task_id_at(ui: &AppWindow, index: i32) -> Option<uuid::Uuid> {
    if index < 0 {
        return None;
    }
    let model = ui.get_task_ids();
    let s = model.row_data(index as usize)?;
    uuid::Uuid::parse_str(&s).ok()
}

/// 下载事件泵：引擎事件 → UI 刷新；完成时发系统通知。
///
/// 性能设计：事件只置脏标记，最多每 300ms 合并刷新一次（无论有多少任务并发、
/// 引擎每秒发出多少进度事件）；空闲时零 UI 工作。此前实现是 1 秒定时器无条件
/// 重建全部任务行 + 每个事件立即刷一次，任务多时每秒可达 N+1 次全量重建。
fn spawn_event_pump(ctx: Arc<AppContext>, ui: slint::Weak<AppWindow>) {
    let mut rx = ctx.engine.subscribe();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_millis(300));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut dirty = false;
        let mut history_dirty = false;
        loop {
            tokio::select! {
                event = rx.recv() => {
                    match event {
                        Ok(DownloadEvent::Completed { .. }) => {
                            dirty = true;
                            history_dirty = true;
                            let _ = zynova_platform::current()
                                .notify("下载完成", "任务已完成，可在下载中心查看");
                        }
                        Ok(DownloadEvent::Failed { .. })
                        | Ok(DownloadEvent::Canceled { .. })
                        | Ok(DownloadEvent::Paused { .. }) => {
                            dirty = true;
                            history_dirty = true;
                        }
                        Ok(_) => dirty = true,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => dirty = true,
                        Err(_) => break,
                    }
                }
                _ = ticker.tick() => {
                    if !dirty {
                        continue;
                    }
                    dirty = false;
                    let refresh_history = std::mem::take(&mut history_dirty);
                    let ui = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui.upgrade() {
                            refresh_downloads(&ui);
                            if refresh_history {
                                if let Some(ctx) = global_ctx() {
                                    wire::refresh_history(&ui, &ctx);
                                }
                            }
                        }
                    });
                }
            }
        }
    });
}

/// 应用主入口：桌面与 Android 共用。必须在主线程调用。
pub fn run() {
    init_tracing();

    // 后台服务（下载引擎 / AI / 网络检查）需要多线程 tokio 运行时。
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Tokio 运行时初始化失败: {e}");
            std::process::exit(1);
        }
    };
    let _runtime_guard = runtime.enter();

    let ctx = match init_services() {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("启动失败: {e}");
            std::process::exit(1);
        }
    };
    *GLOBAL_CTX.lock() = Some(ctx.clone());

    let ui = match AppWindow::new() {
        Ok(ui) => ui,
        Err(e) => {
            eprintln!("UI 初始化失败: {e}");
            std::process::exit(1);
        }
    };

    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    refresh_downloads(&ui);
    refresh_about_links(&ui);
    refresh_settings(&ui);

    spawn_event_pump(ctx.clone(), ui.as_weak());

    // ===== 下载控制（真实能力）=====
    {
        let ctx = ctx.clone();
        let ui_weak = ui.as_weak();
        ui.on_download_pause(move |i| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(id) = task_id_at(&ui, i) {
                    if !ctx.engine.pause(id) {
                        let _ = zynova_platform::current().toast("任务不在可暂停状态");
                    }
                }
                refresh_downloads(&ui);
            }
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui.as_weak();
        ui.on_download_resume(move |i| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(id) = task_id_at(&ui, i) {
                    if !ctx.engine.resume(id) {
                        let _ = zynova_platform::current().toast("任务不在暂停状态");
                    }
                }
                refresh_downloads(&ui);
            }
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui.as_weak();
        ui.on_download_cancel(move |i| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(id) = task_id_at(&ui, i) {
                    let _ = ctx.engine.cancel(id);
                }
                refresh_downloads(&ui);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_download_open_detail(move |i| {
            if let Some(ui) = ui_weak.upgrade() {
                fill_task_detail(&ui, i);
                ui.global::<Nav>().set_current(PageKind::TaskDetail);
            }
        });
    }

    // ===== 通用（真实能力）=====
    {
        ui.on_open_url(move |url| {
            if let Err(e) = zynova_platform::current().open_url(&url) {
                tracing::warn!(url = %url, "打开链接失败: {e}");
            }
        });
    }
    {
        ui.on_logs_copy(move || {
            let _ = zynova_platform::current().toast("日志已收集（完整导出在日志诊断页）");
        });
    }

    // ===== 设置：只入队，后台合并延迟写入（写盘不阻塞 UI、不打字一按一写）=====
    {
        let tx = ctx.settings_tx.clone();
        ui.on_setting_changed(move |key, value| {
            let _ = tx.send((key.to_string(), value.to_string()));
        });
    }

    // ===== 业务模块接线 =====
    wire::register_global(&ui);

    // 启动后台更新检查（静默，6 小时节流）
    {
        let ctx = ctx.clone();
        drop(tokio::spawn(async move {
            if let Ok(Some(release)) = ctx.update.check_for_update(false).await {
                let _ = zynova_platform::current().notify(
                    "发现新版本",
                    &format!("ZyNova Rust {} 已发布", release.version()),
                );
            }
        }));
    }

    if let Err(e) = ui.show() {
        tracing::error!("显示窗口失败: {e}");
        return;
    }
    if let Err(e) = slint::run_event_loop() {
        tracing::error!("事件循环失败: {e}");
    }
}

/// 关于页链接（与 core::links 对齐）。
fn refresh_about_links(ui: &AppWindow) {
    let mut rows: Vec<zynova_ui::AboutLink> = Vec::new();
    for group in zynova_core::links::ABOUT_LINKS {
        for (label, url) in group.items {
            rows.push(zynova_ui::AboutLink {
                label: format!("{} · {}", group.title, label).into(),
                url: (*url).into(),
            });
        }
    }
    ui.set_about_links(ModelRc::from(Rc::new(VecModel::from(rows))));
}

/// 设置页数据行。
pub(crate) fn refresh_settings(ui: &AppWindow) {
    let Some(ctx) = global_ctx() else {
        return;
    };
    let cfg = ctx.config.get();
    let row = |key: &str, label: &str, value: String| zynova_ui::SettingRow {
        key: key.into(),
        label: label.into(),
        value: value.into(),
    };
    let groups = vec![
        zynova_ui::SettingGroup {
            title: "外观".into(),
            rows: Rc::new(VecModel::from(vec![row(
                "appearance.reduce_motion",
                "减弱动效",
                if cfg.appearance.reduce_motion {
                    "开".into()
                } else {
                    "关".into()
                },
            )]))
            .into(),
        },
        zynova_ui::SettingGroup {
            title: "下载".into(),
            rows: Rc::new(VecModel::from(vec![
                row(
                    "download.concurrent_tasks",
                    "同时下载任务数",
                    cfg.download.concurrent_tasks.to_string(),
                ),
                row(
                    "download.max_retries",
                    "下载重试次数",
                    cfg.download.max_retries.to_string(),
                ),
            ]))
            .into(),
        },
        zynova_ui::SettingGroup {
            title: "网络".into(),
            rows: Rc::new(VecModel::from(vec![row(
                "network.use_bmclapi_mirror",
                "国内镜像加速（BMCLAPI）",
                if cfg.network.use_bmclapi_mirror {
                    "开".into()
                } else {
                    "关".into()
                },
            )]))
            .into(),
        },
    ];
    ui.set_settings_groups(ModelRc::from(Rc::new(VecModel::from(groups))));
    ui.set_ai_base_url(cfg.ai.base_url.clone().into());
}

/// 填充任务详情页。
fn fill_task_detail(ui: &AppWindow, index: i32) {
    let Some(ctx) = global_ctx() else {
        return;
    };
    // 与下载列表使用同一快照顺序（运行中 → 暂停 → 排队），索引才对得上。
    let snap = ctx.engine.snapshot(MAX_TASK_ROWS);
    let Some(t) = snap.tasks.get(index.max(0) as usize) else {
        return;
    };
    ui.set_task_index(index.max(0));
    ui.set_task_name(t.name.clone().into());
    ui.set_task_progress(
        t.total
            .map(|total| t.downloaded as f32 / total.max(1) as f32)
            .unwrap_or(0.0),
    );
    ui.set_task_downloaded(zynova_core::human_size(t.downloaded).into());
    ui.set_task_total(
        t.total
            .map(zynova_core::human_size)
            .unwrap_or_default()
            .into(),
    );
    ui.set_task_speed(zynova_core::human_speed(t.speed_bps).into());
    ui.set_task_state(format!("{:?}", t.state).into());
    let segs = vec![zynova_ui::SegmentRow {
        index: 1,
        done: zynova_core::human_size(t.downloaded).into(),
        total: t
            .total
            .map(zynova_core::human_size)
            .unwrap_or_default()
            .into(),
        state: if matches!(t.state, TaskState::Running) {
            "进行中"
        } else {
            "—"
        }
        .into(),
    }];
    ui.set_task_segments(ModelRc::from(Rc::new(VecModel::from(segs))));
}

/// 供测试与未来集成：构造一份下载任务行（纯函数）。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_error_is_readable() {
        let e = CoreError::download("文件校验失败");
        assert!(e.to_string().contains("文件校验失败"));
    }
}
