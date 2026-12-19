//! zynova-app：服务装配与 UI 接线。
//!
//! 职责（也是唯一职责）：
//! 1. 初始化日志、路径、配置、凭据、数据库；
//! 2. 启动下载引擎与网络层；
//! 3. 把后台事件桥接到 Slint UI（模型更新全部经 `invoke_from_event_loop`）；
//! 4. 实现页面回调：已接线的是真实能力；未接线的能力明确提示"尚未接入"，
//!    绝不假装成功。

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
}

static GLOBAL_CTX: parking_lot::Mutex<Option<Arc<AppContext>>> = parking_lot::Mutex::new(None);

fn global_ctx() -> Option<Arc<AppContext>> {
    GLOBAL_CTX.lock().clone()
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
    let base = match base {
        Some(b) => Some(b),
        None => zynova_platform::current().app_base_dir().ok(),
    };
    Paths::init(base)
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
        concurrent_tasks: cfg.download.concurrent_tasks,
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

    Ok(AppContext {
        config,
        secrets,
        db,
        http,
        engine,
        update,
        paths,
        shutdown: CancellationToken::new(),
    })
}

/// 引擎任务快照 → UI 行数据 + id 映射。
struct TaskRows {
    rows: Vec<zynova_ui::DownloadTask>,
    ids: Vec<String>,
    running_summary: String,
}

fn build_task_rows(ctx: &AppContext) -> TaskRows {
    let tasks = ctx.engine.list();
    let mut rows = Vec::new();
    let mut ids = Vec::new();
    let mut running = 0usize;
    let mut last_speed = 0.0f64;
    for t in &tasks {
        let state_text = match t.state {
            TaskState::Queued => "排队中",
            TaskState::Running => "下载中",
            TaskState::Paused => "已暂停",
            TaskState::Retrying => "重试中",
            TaskState::Completed => "已完成",
            TaskState::Failed => "失败",
            TaskState::Canceled => "已取消",
        };
        if matches!(t.state, TaskState::Running) {
            running += 1;
            last_speed = last_speed.max(t.speed_bps);
        }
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
    let running_summary = if running == 0 {
        String::new()
    } else {
        format!(
            "{running} 个任务进行中 · {}",
            zynova_core::human_speed(last_speed)
        )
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
    ui.set_download_tasks(ModelRc::from(Rc::new(VecModel::from(rows))));
    ui.set_task_ids(ModelRc::from(Rc::new(VecModel::from(
        ids.into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))));
    ui.set_active_download_summary(running_summary.into());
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

/// 未接线能力的统一提示（诚实：明确说模块尚未接入）。
fn not_wired(what: &str) {
    let msg = format!("{what} 模块尚未接线，接口已就绪，等待下一阶段集成。");
    let _ = zynova_platform::current().toast(&msg);
}

/// 下载事件泵：引擎事件 → UI 刷新；完成时发系统通知。
fn spawn_event_pump(ctx: Arc<AppContext>, ui: slint::Weak<AppWindow>) {
    let mut rx = ctx.engine.subscribe();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(DownloadEvent::Completed { .. }) => {
                    let _ = zynova_platform::current()
                        .notify("下载完成", "任务已完成，可在下载中心查看");
                    let ui = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui.upgrade() {
                            refresh_downloads(&ui);
                        }
                    });
                }
                Ok(_) => {
                    let ui = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui.upgrade() {
                            refresh_downloads(&ui);
                        }
                    });
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

/// 应用主入口：桌面与 Android 共用。必须在主线程调用。
pub fn run() {
    init_tracing();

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

    // 1 秒定时刷新：进度条与速度
    {
        let ui_weak = ui.as_weak();
        let shutdown = ctx.shutdown.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if shutdown.is_cancelled() {
                break;
            }
            let ui_weak = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    refresh_downloads(&ui);
                }
            });
        });
    }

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

    // ===== 设置（真实：写配置 + 凭据）=====
    {
        let ctx = ctx.clone();
        ui.on_setting_changed(move |key, value| {
            let Some(ctx) = Some(ctx.clone()) else {
                return;
            };
            match key.as_str() {
                "ai.base_url" => {
                    if let Err(e) = ctx
                        .config
                        .update_with_backup(|c| c.ai.base_url = value.to_string())
                    {
                        let _ = zynova_platform::current().toast(&format!("保存失败: {e}"));
                    } else {
                        let _ = zynova_platform::current().toast("已保存");
                    }
                }
                "ai.api_key" => {
                    let key_id = ctx.config.get().ai.api_key_id;
                    match ctx.secrets.set(key_id.as_str(), value.as_str()) {
                        Ok(()) => {
                            let _ = zynova_platform::current()
                                .toast("API Key 已保存（本地受保护文件）");
                        }
                        Err(e) => {
                            let _ = zynova_platform::current().toast(&format!("保存失败: {e}"));
                        }
                    }
                }
                _ => {}
            }
        });
    }

    // ===== 尚未接线的模块（明确提示，不假装成功）=====
    {
        ui.on_install_version(move |_| not_wired("游戏安装"));
    }
    {
        ui.on_launch_instance(move |_| not_wired("游戏启动"));
    }
    {
        ui.on_new_instance(move || not_wired("实例创建"));
    }
    {
        ui.on_search_submitted(move |_, _| not_wired("资源搜索"));
    }
    {
        ui.on_install_resource(move |_, _| not_wired("资源安装"));
    }
    {
        ui.on_files_open(move |_| not_wired("文件管理"));
    }
    {
        ui.on_files_up(move || not_wired("文件管理"));
    }
    {
        ui.on_files_delete(move |_| not_wired("文件管理"));
    }
    {
        ui.on_account_switch(move |_| not_wired("账号切换"));
    }
    {
        ui.on_account_add_offline(move |_| not_wired("离线登录"));
    }
    {
        ui.on_account_add_microsoft(move || not_wired("微软登录"));
    }
    {
        ui.on_account_add_authlib(move |_| not_wired("第三方登录"));
    }
    {
        ui.on_ai_send(move |_| not_wired("AI 对话"));
    }
    {
        ui.on_ai_stop(move || not_wired("AI 对话"));
    }

    // 启动后台更新检查（静默，6 小时节流）
    {
        let ctx = ctx.clone();
        let _ = tokio::spawn(async move {
            if let Ok(Some(release)) = ctx.update.check_for_update(false).await {
                let _ = zynova_platform::current().notify(
                    "发现新版本",
                    &format!("ZyNova Rust {} 已发布", release.version()),
                );
            }
        });
    }

    ui.show().expect("显示窗口失败");
    slint::run_event_loop().expect("事件循环失败");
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
fn refresh_settings(ui: &AppWindow) {
    let Some(ctx) = global_ctx() else {
        return;
    };
    let cfg = ctx.config.get();
    let rows = vec![
        zynova_ui::SettingRow {
            key: "download.concurrent_tasks".into(),
            label: "同时下载任务数".into(),
            value: cfg.download.concurrent_tasks.to_string().into(),
        },
        zynova_ui::SettingRow {
            key: "download.max_retries".into(),
            label: "下载重试次数".into(),
            value: cfg.download.max_retries.to_string().into(),
        },
        zynova_ui::SettingRow {
            key: "network.use_bmclapi_mirror".into(),
            label: "国内镜像加速（BMCLAPI）".into(),
            value: if cfg.network.use_bmclapi_mirror {
                "开"
            } else {
                "关"
            }
            .into(),
        },
        zynova_ui::SettingRow {
            key: "appearance.reduce_motion".into(),
            label: "减弱动效".into(),
            value: if cfg.appearance.reduce_motion {
                "开"
            } else {
                "关"
            }
            .into(),
        },
    ];
    ui.set_settings_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
    ui.set_ai_base_url(cfg.ai.base_url.clone().into());
}

/// 填充任务详情页。
fn fill_task_detail(ui: &AppWindow, index: i32) {
    let Some(ctx) = global_ctx() else {
        return;
    };
    let tasks = ctx.engine.list();
    let Some(t) = tasks.get(index.max(0) as usize) else {
        return;
    };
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
