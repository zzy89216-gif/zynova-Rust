// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 业务接线：把各模块能力接到 Slint UI 回调（全部为真实实现）。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model, ModelRc, VecModel};
use tokio_util::sync::CancellationToken;
use zynova_core::{CoreError, CoreResult};
use zynova_download::{Priority, TaskSpec};
use zynova_game::instance::CreateRequest;
use zynova_game::rules::{Features, OsContext};
use zynova_game::version_json::parse_version_json;
use zynova_storage::InstanceRow;
use zynova_ui::AppWindow;

use crate::{global_ctx, AppContext};

/// CurseForge API Key 在凭据仓中的键名。
pub const CURSEFORGE_KEY_ID: &str = "curseforge_api_key";

fn toast(msg: &str) {
    let _ = zynova_platform::current().toast(msg);
}

/// 从任意线程安全地回到 UI 线程改界面。
fn ui_call(ui: &slint::Weak<AppWindow>, f: impl FnOnce(&AppWindow) + Send + 'static) {
    let ui = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui.upgrade() {
            f(&ui);
        }
    });
}

/// 资源搜索结果行（纯数据，可跨线程；slint 结构体在 UI 线程构建）。
#[derive(Clone)]
struct ResourceRow {
    id: String,
    title: String,
    subtitle: String,
    downloads: String,
    icon_hint: String,
    icon_url: Option<String>,
    toggle: bool,
}

thread_local! {
    /// 当前资源列表模型（只在 UI 线程读写；图标回填用）。
    static RESOURCE_MODEL: std::cell::RefCell<
        Option<Rc<slint::VecModel<zynova_ui::ResourceItem>>>,
    > = const { std::cell::RefCell::new(None) };
}

/// 资源图标缓存：URL → 解码后的 RGBA（宽、高、像素）。UI 线程转 Image。
type IconRgba = (u32, u32, Vec<u8>);

fn icon_cache() -> &'static parking_lot::Mutex<HashMap<String, IconRgba>> {
    static CACHE: std::sync::OnceLock<parking_lot::Mutex<HashMap<String, IconRgba>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

fn icon_cache_get(url: &str) -> Option<IconRgba> {
    icon_cache().lock().get(url).cloned()
}

fn icon_cache_put(url: &str, rgba: IconRgba) {
    icon_cache().lock().insert(url.to_string(), rgba);
}

fn decode_icon(bytes: &[u8]) -> Option<IconRgba> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((w, h, rgba.into_raw()))
}

/// 把解码好的图标写进资源列表第 idx 行（UI 线程调用，走 thread_local 模型）。
fn set_resource_icon(idx: usize, rgba: &IconRgba) {
    RESOURCE_MODEL.with(|cell| {
        let binding = cell.borrow();
        let Some(vm) = binding.as_ref() else {
            return;
        };
        let Some(mut item) = vm.row_data(idx) else {
            return;
        };
        item.icon = slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
            &rgba.2, rgba.0, rgba.1,
        ));
        item.has_icon = true;
        vm.set_row_data(idx, item);
    });
}

fn fmt_millis(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// 版本 JSON / 客户端 jar 目录。
pub fn versions_dir(ctx: &AppContext) -> PathBuf {
    ctx.paths.games_dir().join("versions")
}

/// 共享库目录。
pub fn libraries_dir(ctx: &AppContext) -> PathBuf {
    ctx.paths.games_dir().join("libraries")
}

/// 共享资产目录。
pub fn assets_dir(ctx: &AppContext) -> PathBuf {
    ctx.paths.games_dir().join("assets")
}

fn curseforge(ctx: &AppContext) -> Arc<zynova_mods::curseforge::CurseForgeClient> {
    ctx.curseforge.lock().clone()
}

/// 当前目标实例（资源安装 / 搜索过滤用）。没有实例时返回 None。
fn target_instance(ctx: &AppContext) -> Option<InstanceRow> {
    let rows = ctx.instances.list().ok()?;
    let mut guard = ctx.target_instance.lock();
    if let Some(id) = guard.clone() {
        if let Some(row) = rows.iter().find(|r| r.id == id) {
            return Some(row.clone());
        }
    }
    let first = rows.first().cloned();
    *guard = first.as_ref().map(|r| r.id.clone());
    first
}

fn unique_instance_name(ctx: &AppContext, base: &str) -> String {
    let existing: HashSet<String> = ctx
        .instances
        .list()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.name)
        .collect();
    if !existing.contains(base) {
        return base.to_string();
    }
    for i in 2..1000 {
        let cand = format!("{base} ({i})");
        if !existing.contains(&cand) {
            return cand;
        }
    }
    format!("{base} ({})", uuid::Uuid::new_v4().simple())
}

fn version_type_label(kind: zynova_game::VersionType) -> &'static str {
    use zynova_game::VersionType::*;
    match kind {
        Release => "正式版",
        Snapshot => "快照",
        OldBeta => "旧测试版",
        OldAlpha => "旧测试版",
        Unknown => "未知",
    }
}

// ===========================================================================
// UI 刷新（必须在 UI 线程调用）
// ===========================================================================

pub fn refresh_instances(ui: &AppWindow, ctx: &AppContext) {
    let mut rows = ctx.instances.list().unwrap_or_default();
    // 最近游玩优先（与首页「继续游玩」语义一致），默认选中 = 最新游玩的实例
    rows.sort_by_key(|r| std::cmp::Reverse(r.last_played));
    {
        let mut guard = ctx.target_instance.lock();
        let valid = guard
            .as_ref()
            .map(|id| rows.iter().any(|r| &r.id == id))
            .unwrap_or(false);
        if !valid {
            *guard = rows.first().map(|r| r.id.clone());
        }
    }
    let items: Vec<zynova_ui::InstanceItem> = rows
        .iter()
        .map(|r| zynova_ui::InstanceItem {
            id: r.id.clone().into(),
            name: r.name.clone().into(),
            game_version: r.game_version.clone().into(),
            loader: r.loader.clone().into(),
            last_played: r.last_played.map(fmt_millis).unwrap_or_default().into(),
        })
        .collect();
    ui.set_instances(ModelRc::from(Rc::new(VecModel::from(items))));

    // 「继续游玩」语义：按上次游玩时间倒序（从未游玩的排最后），
    // hero 卡用模型索引直取，条内零拷贝，避免中间转换。
    let mut sorted: Vec<_> = rows.iter().collect();
    sorted.sort_by_key(|r| std::cmp::Reverse(r.last_played));
    let recent: Vec<zynova_ui::HomeInstance> = sorted
        .iter()
        .take(5)
        .map(|r| zynova_ui::HomeInstance {
            name: r.name.clone().into(),
            version: r.game_version.clone().into(),
            loader: r.loader.clone().into(),
            last_played: r
                .last_played
                .map(fmt_millis)
                .unwrap_or_else(|| "暂未游玩".into())
                .into(),
        })
        .collect();
    ui.set_recent_instances(ModelRc::from(Rc::new(VecModel::from(recent))));
}

pub fn refresh_accounts(ui: &AppWindow, ctx: &AppContext) {
    let current = ctx.accounts.current_account().ok().flatten().map(|a| a.id);
    let rows = ctx.accounts.list_accounts().unwrap_or_default();
    let items: Vec<zynova_ui::AccountItem> = rows
        .iter()
        .map(|a| zynova_ui::AccountItem {
            username: a.username.clone().into(),
            kind: match a.kind.as_str() {
                "offline" => "离线账号",
                "microsoft" => "微软账号",
                "authlib" => "外置账号",
                _ => "账号",
            }
            .into(),
            current: current.as_deref() == Some(a.id.as_str()),
        })
        .collect();
    ui.set_accounts(ModelRc::from(Rc::new(VecModel::from(items))));
}

/// 已安装版本集合（带缓存）。安装完成后调用 [`invalidate_installed_cache`]。
fn installed_versions(ctx: &AppContext) -> HashSet<String> {
    if let Some(set) = ctx.installed_cache.lock().clone() {
        return set;
    }
    let mut set: HashSet<String> = ctx
        .instances
        .list()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.game_version)
        .collect();
    let vdir = versions_dir(ctx);
    if let Ok(rd) = std::fs::read_dir(&vdir) {
        for e in rd.flatten() {
            if let Some(name) = e.file_name().to_str() {
                if e.path().join(format!("{name}.json")).exists() {
                    set.insert(name.to_string());
                }
            }
        }
    }
    *ctx.installed_cache.lock() = Some(set.clone());
    set
}

/// 使已安装版本缓存失效（安装 / 创建实例后调用）。
pub fn invalidate_installed_cache(ctx: &AppContext) {
    *ctx.installed_cache.lock() = None;
}

pub fn refresh_versions(ui: &AppWindow, ctx: &AppContext) {
    // Arc 克隆（O(1)），不再每次刷新复制 700+ 条清单。
    let manifest = ctx.manifest.lock().clone();
    let Some(manifest) = manifest else {
        return;
    };
    let filter = ctx.version_filter.lock().to_lowercase();
    let type_filter = *ctx.version_type_filter.lock();
    // 已安装集合走缓存：之前每次按键都要对 700+ 个版本各做一次磁盘存在性检查。
    let installed = installed_versions(ctx);
    let mut items: Vec<zynova_ui::VersionEntry> = manifest
        .versions
        .iter()
        .filter(|v| filter.is_empty() || v.id.to_lowercase().contains(&filter))
        .filter(|v| match type_filter {
            1 => matches!(v.kind, zynova_game::VersionType::Release),
            2 => matches!(v.kind, zynova_game::VersionType::Snapshot),
            3 => matches!(
                v.kind,
                zynova_game::VersionType::OldBeta | zynova_game::VersionType::OldAlpha
            ),
            _ => true,
        })
        .map(|v| zynova_ui::VersionEntry {
            id: v.id.clone().into(),
            r#type: version_type_label(v.kind).into(),
            release_time: v.release_time.chars().take(10).collect::<String>().into(),
            installed: installed.contains(&v.id),
        })
        .collect();
    // 一次最多渲染 200 条（官方清单 700+ 条），输入关键词可缩小范围。
    let total = items.len();
    items.truncate(150);
    ui.set_versions_total(total as i32);
    ui.set_versions(ModelRc::from(Rc::new(VecModel::from(items))));
}

pub fn refresh_history(ui: &AppWindow, ctx: &AppContext) {
    let rows = ctx.db.download_history(100).unwrap_or_default();
    let items: Vec<zynova_ui::DownloadHistoryItem> = rows
        .iter()
        .map(|r| zynova_ui::DownloadHistoryItem {
            name: r.name.clone().into(),
            state: match r.status.as_str() {
                "completed" => "已完成",
                "failed" => "失败",
                "canceled" => "已取消",
                "paused" => "已暂停",
                "running" => "下载中",
                _ => "记录",
            }
            .into(),
            size: r
                .size
                .map(zynova_core::human_size)
                .unwrap_or_default()
                .into(),
        })
        .collect();
    ui.set_download_history(ModelRc::from(Rc::new(VecModel::from(items))));
}

pub fn refresh_files(ui: &AppWindow, ctx: &AppContext) {
    let path = ctx.files_path.lock().clone();
    let mut entries: Vec<(bool, String, u64)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&path) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            entries.push((is_dir, name, size));
        }
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let items: Vec<zynova_ui::FileEntry> = entries
        .into_iter()
        .map(|(is_dir, name, size)| zynova_ui::FileEntry {
            name: name.into(),
            kind: if is_dir { "dir" } else { "file" }.into(),
            size: if is_dir {
                String::new()
            } else {
                zynova_core::human_size(size)
            }
            .into(),
        })
        .collect();
    ui.set_files_path(path.display().to_string().into());
    ui.set_file_entries(ModelRc::from(Rc::new(VecModel::from(items))));
}

// ===========================================================================
// 异步操作
// ===========================================================================

async fn fetch_text(ctx: &AppContext, url: &str) -> CoreResult<String> {
    let resp = ctx
        .http
        .raw()
        .get(url)
        .send()
        .await
        .map_err(|e| CoreError::network(format!("请求失败: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(CoreError::network(format!("HTTP {}", status.as_u16())));
    }
    resp.text()
        .await
        .map_err(|e| CoreError::network(format!("读取响应失败: {e}")))
}

fn manifest_cache_path(ctx: &AppContext) -> PathBuf {
    ctx.paths.cache_dir().join("version_manifest.json")
}

/// 读磁盘上的版本清单缓存（上次成功拉取的结果），用于启动时立即展示。
fn load_cached_manifest(ctx: &AppContext) -> Option<Arc<zynova_game::VersionManifest>> {
    let text = std::fs::read_to_string(manifest_cache_path(ctx)).ok()?;
    let manifest = zynova_game::manifest::parse_manifest(&text).ok()?;
    Some(Arc::new(manifest))
}

/// 在线拉取清单并写缓存（失败只记录，不影响已缓存的清单）。
async fn fetch_and_store_manifest(
    ctx: &AppContext,
) -> CoreResult<Arc<zynova_game::VersionManifest>> {
    let use_mirror = ctx.config.get().network.use_bmclapi_mirror;
    let manifest = Arc::new(zynova_game::manifest::fetch_manifest(use_mirror).await?);
    if let Ok(text) = serde_json::to_string(&*manifest) {
        let path = manifest_cache_path(ctx);
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let _ = tokio::fs::write(&path, text).await;
    }
    *ctx.manifest.lock() = Some(manifest.clone());
    Ok(manifest)
}

async fn ensure_manifest(ctx: &AppContext) -> CoreResult<Arc<zynova_game::VersionManifest>> {
    if let Some(m) = ctx.manifest.lock().clone() {
        return Ok(m);
    }
    if let Some(m) = load_cached_manifest(ctx) {
        *ctx.manifest.lock() = Some(m.clone());
        return Ok(m);
    }
    fetch_and_store_manifest(ctx).await
}

/// 启动加载：先用磁盘缓存立刻刷新 UI，再后台联网更新（成功才替换）。
pub async fn load_manifest(ctx: Arc<AppContext>, ui: slint::Weak<AppWindow>) {
    let cached = ctx
        .manifest
        .lock()
        .clone()
        .or_else(|| load_cached_manifest(&ctx));
    let had_cache = cached.is_some();
    if let Some(m) = cached {
        *ctx.manifest.lock() = Some(m);
        let ctx_ui = ctx.clone();
        ui_call(&ui, move |ui| refresh_versions(ui, &ctx_ui));
    }
    match fetch_and_store_manifest(&ctx).await {
        Ok(_) => ui_call(&ui, move |ui| refresh_versions(ui, &ctx)),
        Err(e) => {
            tracing::warn!("版本清单联网更新失败: {e}");
            if !had_cache {
                let msg = format!("版本列表获取失败: {e}");
                let _ = zynova_platform::current().notify("版本列表", &msg);
            }
        }
    }
}

async fn do_install_version(ctx: Arc<AppContext>, id: String) -> CoreResult<()> {
    // Android：写入公共游戏目录前先确认「所有文件访问」权限
    zynova_platform::current().ensure_external_storage()?;
    let cfg = ctx.config.get();
    let use_mirror = cfg.network.use_bmclapi_mirror;
    let manifest = ensure_manifest(&ctx).await?;
    let entry = manifest
        .find(&id)
        .cloned()
        .ok_or_else(|| CoreError::game(format!("版本不存在: {id}")))?;
    let vjson_url = zynova_game::manifest::mirror_url(&entry.url, use_mirror);
    let text = fetch_text(&ctx, &vjson_url).await?;
    let version = parse_version_json(&text)?;
    let vdir = versions_dir(&ctx).join(&id);
    tokio::fs::create_dir_all(&vdir).await?;
    tokio::fs::write(vdir.join(format!("{id}.json")), &text).await?;

    // 客户端 jar
    if let Some(client) = version
        .downloads
        .as_ref()
        .and_then(|d| d.client.as_ref())
        .filter(|c| !c.url.is_empty())
    {
        let mut spec = TaskSpec::new(
            format!("client {id}"),
            zynova_game::manifest::mirror_url(&client.url, use_mirror),
            vdir.join(format!("{id}.jar")),
        )
        .with_priority(Priority::High)
        .with_tag("mc-client");
        if let Some(sha1) = &client.sha1 {
            spec = spec.with_sha1(sha1.clone());
        }
        if let Some(size) = client.size {
            if size > 0 {
                spec = spec.with_size(size);
            }
        }
        ctx.engine.enqueue(spec);
    }

    // 库与 natives
    let os = OsContext::current();
    let features = Features::new();
    let resolved = zynova_game::libraries::resolve_libraries(&version, &os, &features)?;
    let libdir = libraries_dir(&ctx);
    let mut batch = zynova_game::libraries::library_tasks(&resolved, &libdir, use_mirror);

    // 资产索引 + 资产对象
    if let Some(ai) = version
        .asset_index
        .as_ref()
        .filter(|a| !a.id.is_empty() && !a.url.is_empty())
    {
        let idx_text = fetch_text(
            &ctx,
            &zynova_game::manifest::mirror_url(&ai.url, use_mirror),
        )
        .await?;
        let idx_dir = assets_dir(&ctx).join("indexes");
        tokio::fs::create_dir_all(&idx_dir).await?;
        tokio::fs::write(idx_dir.join(format!("{}.json", ai.id)), &idx_text).await?;
        let index = zynova_game::assets::parse_asset_index(&idx_text)?;
        batch.extend(zynova_game::assets::asset_tasks(
            &index,
            &assets_dir(&ctx),
            use_mirror,
        )?);
    }
    // 库 + 资产一次性批量入队（单事务写库，避免上千次逐条提交）
    ctx.engine.enqueue_many(batch);

    // 自动创建实例（同名已存在则跳过）
    let exists = ctx
        .instances
        .list()?
        .into_iter()
        .any(|r| r.name == id && r.game_version == id);
    if !exists {
        let name = unique_instance_name(&ctx, &id);
        ctx.instances
            .create(CreateRequest {
                name,
                game_version: id.clone(),
                loader: "vanilla".to_string(),
                loader_version: None,
                java_major: None,
                notes: String::new(),
            })
            .await?;
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
async fn do_launch(ctx: Arc<AppContext>, name: String) -> CoreResult<()> {
    let row = ctx
        .instances
        .list()?
        .into_iter()
        .find(|r| r.name == name)
        .ok_or_else(|| CoreError::game(format!("实例不存在: {name}")))?;
    let vjson_path = versions_dir(&ctx)
        .join(&row.game_version)
        .join(format!("{}.json", row.game_version));
    let text = tokio::fs::read_to_string(&vjson_path).await.map_err(|_| {
        CoreError::game(format!(
            "未找到版本 {} 的 JSON，请先到版本管理安装该版本",
            row.game_version
        ))
    })?;
    let version = parse_version_json(&text)?;
    let os = OsContext::current();
    let features = Features::new();
    let resolved = zynova_game::libraries::resolve_libraries(&version, &os, &features)?;
    let libdir = libraries_dir(&ctx);
    let config = ctx.instances.load_config(&row.id).await.unwrap_or_default();
    let inst_dir = ctx.instances.instance_dir(&row.id)?;
    let natives_dir = inst_dir.join("natives");
    for task in zynova_game::libraries::native_extract_tasks(&resolved, &libdir, &natives_dir) {
        if task.jar.exists() {
            if let Err(e) = zynova_game::libraries::extract_natives(&task.jar, &task.dest_dir) {
                tracing::warn!(jar = %task.jar.display(), "解包 natives 失败: {e}");
            }
        }
    }
    let mut cp = zynova_game::libraries::classpath_entries(&resolved, &libdir);
    cp.push(
        versions_dir(&ctx)
            .join(&row.game_version)
            .join(format!("{}.jar", row.game_version)),
    );
    let java_bin = match config.java_path.as_deref() {
        Some(p) if std::path::Path::new(p).exists() => PathBuf::from(p),
        _ => {
            let jres = zynova_game::java::discover_all(&ctx.paths.jres_dir()).await;
            jres.first()
                .map(|j| j.path.clone())
                .unwrap_or_else(|| PathBuf::from(zynova_game::java::java_executable_name()))
        }
    };
    let account = ctx
        .accounts
        .current_account()?
        .ok_or_else(|| CoreError::auth("请先在账号管理添加并选择一个账号"))?;
    let profile = ctx.accounts.prepare_launch(&account.id).await?;
    let lctx = zynova_game::LaunchContext {
        username: profile.username.clone(),
        uuid: profile.uuid_undashed(),
        access_token: profile.access_token.clone(),
        assets_dir: assets_dir(&ctx),
        game_dir: inst_dir.clone(),
        version: version.id.clone(),
        user_type: profile.user_type.as_str().to_string(),
        client_id: String::new(),
        xuid: String::new(),
    };
    let mut opts = zynova_game::LaunchOptions::new(java_bin);
    opts.memory_mb = config.memory_mb;
    opts.natives_dir = natives_dir;
    opts.libraries_dir = libdir;
    opts.classpath = cp;
    opts.extra_jvm_args = config.jvm_args.clone();
    opts.os = os;
    opts.features = features;
    opts.resolution = config.resolution.map(|r| (r.width, r.height));
    let cmd = zynova_game::launch::build_launch_command(&version, &lctx, &opts)?;
    ctx.instances.touch_played(&row.id)?;
    toast(&format!("正在启动 {}", row.name));
    tokio::spawn(async move {
        match zynova_game::launch::spawn(&cmd, &inst_dir).await {
            Ok(status) => toast(&format!("游戏已退出（{status}）")),
            Err(e) => toast(&format!("游戏进程异常退出: {e}")),
        }
    });
    Ok(())
}

#[cfg(target_os = "android")]
async fn do_launch(ctx: Arc<AppContext>, name: String) -> CoreResult<()> {
    let row = ctx
        .instances
        .list()?
        .into_iter()
        .find(|r| r.name == name)
        .ok_or_else(|| CoreError::game(format!("实例不存在: {name}")))?;
    let account = ctx
        .accounts
        .current_account()?
        .ok_or_else(|| CoreError::auth("请先在账号管理添加并选择一个账号"))?;
    let profile = ctx.accounts.prepare_launch(&account.id).await?;
    ctx.instances.touch_played(&row.id)?;
    let games = ctx.paths.games_dir().display().to_string();
    zynova_platform::current().launch_game(
        &games,
        &row.game_version,
        &profile.username,
        &profile.uuid,
    )?;
    toast(&format!(
        "正在启动 {}（首次启动会先解包运行环境）",
        row.game_version
    ));
    Ok(())
}

async fn do_search(ctx: &AppContext, page: i32, query: &str) -> CoreResult<Vec<ResourceRow>> {
    match page {
        4 | 7 | 8 => {
            let ptype = match page {
                4 => "mod",
                7 => "resourcepack",
                _ => "shader",
            };
            let mut facets: Vec<Vec<String>> = vec![vec![format!("project_type:{ptype}")]];
            if let Some(row) = target_instance(ctx) {
                facets.push(vec![format!("versions:{}", row.game_version)]);
                if page == 4 && row.loader != "vanilla" {
                    facets.push(vec![format!("categories:{}", row.loader)]);
                }
            }
            let req = zynova_mods::modrinth::SearchRequest::new(query.to_string())
                .with_facets(facets)
                .with_limit(20);
            let resp = ctx.modrinth.search_cached(&ctx.db, &req).await?;
            let items: Vec<ResourceRow> = resp
                .hits
                .iter()
                .map(|h| ResourceRow {
                    id: h.project_id.clone(),
                    title: h.title.clone(),
                    subtitle: h.description.clone(),
                    downloads: format!("{} 次下载", h.downloads),
                    icon_hint: h.title.chars().next().unwrap_or('?').to_string(),
                    icon_url: h.icon_url.clone(),
                    toggle: false,
                })
                .collect();
            Ok(items)
        }
        5 => {
            let cf = curseforge(ctx);
            if !cf.has_api_key() {
                return Ok(Vec::new());
            }
            let resp = cf
                .search_cached(
                    &ctx.db,
                    Some(6),
                    query,
                    zynova_mods::curseforge::CfSort::Popularity,
                )
                .await?;
            let items: Vec<ResourceRow> = resp
                .data
                .iter()
                .map(|p| ResourceRow {
                    id: p.id.to_string(),
                    title: p.name.clone(),
                    subtitle: p.summary.clone(),
                    downloads: format!("{} 次下载", p.download_count),
                    icon_hint: p.name.chars().next().unwrap_or('?').to_string(),
                    icon_url: p.icon_url().map(str::to_string),
                    toggle: false,
                })
                .collect();
            Ok(items)
        }
        6 => {
            let Some(row) = target_instance(ctx) else {
                return Err(CoreError::game("请先创建游戏实例"));
            };
            let dir = ctx.instances.instance_dir(&row.id)?;
            let mods = zynova_mods::local::list_mods(&dir)?;
            let q = query.to_lowercase();
            let items: Vec<ResourceRow> = mods
                .into_iter()
                .filter(|m| {
                    q.is_empty()
                        || m.file_name.to_lowercase().contains(&q)
                        || m.meta
                            .as_ref()
                            .map(|meta| meta.name.to_lowercase().contains(&q))
                            .unwrap_or(false)
                })
                .map(|m| {
                    let title = m
                        .meta
                        .as_ref()
                        .map(|meta| meta.name.clone())
                        .unwrap_or_else(|| m.file_name.clone());
                    let subtitle = match &m.meta {
                        Some(meta) => format!(
                            "{} {} · {}",
                            meta.loader,
                            meta.version,
                            if m.disabled { "已禁用" } else { "已启用" }
                        ),
                        None => (if m.disabled { "已禁用" } else { "已启用" }).to_string(),
                    };
                    ResourceRow {
                        id: m.file_name.clone(),
                        icon_hint: title.chars().next().unwrap_or('?').to_string(),
                        title,
                        subtitle,
                        downloads: if m.disabled {
                            "点击启用"
                        } else {
                            "点击禁用"
                        }
                        .to_string(),
                        icon_url: None,
                        toggle: true,
                    }
                })
                .collect();
            Ok(items)
        }
        _ => Ok(Vec::new()),
    }
}

async fn do_install_resource(ctx: &AppContext, page: i32, id: &str) -> CoreResult<String> {
    let Some(row) = target_instance(ctx) else {
        return Err(CoreError::game("请先创建游戏实例"));
    };
    let inst_dir = ctx.instances.instance_dir(&row.id)?;
    match page {
        4 | 7 | 8 => {
            let dir_name = match page {
                4 => "mods",
                7 => "resourcepacks",
                _ => "shaderpacks",
            };
            if page == 4 && row.loader == "vanilla" {
                return Err(CoreError::game(
                    "当前实例是原版，无法安装模组；请使用带加载器的实例",
                ));
            }
            let loaders: Vec<String> = if page == 4 {
                vec![row.loader.clone()]
            } else {
                Vec::new()
            };
            let gvs = vec![row.game_version.clone()];
            let versions = ctx
                .modrinth
                .get_versions_cached(Some(&ctx.db), id, &loaders, &gvs)
                .await?;
            let v = versions
                .first()
                .ok_or_else(|| CoreError::game("没有适配当前游戏版本的可用文件"))?;
            let file = v
                .primary_file()
                .ok_or_else(|| CoreError::game("该版本没有可下载文件"))?;
            let dest = inst_dir.join(dir_name);
            tokio::fs::create_dir_all(&dest).await?;
            let task = file.download_task(&dest)?;
            let name = task.name.clone();
            ctx.engine.enqueue(task);
            Ok(format!("{name} 已加入下载"))
        }
        5 => {
            let mod_id: u64 = id
                .parse()
                .map_err(|_| CoreError::game("无效的 CurseForge 项目 ID"))?;
            let loader = match row.loader.as_str() {
                "fabric" => Some(zynova_mods::curseforge::CfModLoaderType::Fabric),
                "quilt" => Some(zynova_mods::curseforge::CfModLoaderType::Quilt),
                "forge" | "neoforge" => Some(zynova_mods::curseforge::CfModLoaderType::Forge),
                _ => None,
            };
            let cf = curseforge(ctx);
            let file = cf
                .get_latest_file(mod_id, &row.game_version, loader)
                .await?;
            let dest = inst_dir.join("mods");
            tokio::fs::create_dir_all(&dest).await?;
            let task = file.download_task(mod_id, &dest)?;
            let name = task.name.clone();
            ctx.engine.enqueue(task);
            Ok(format!("{name} 已加入下载"))
        }
        6 => {
            let mods = zynova_mods::local::list_mods(&inst_dir)?;
            let m = mods
                .iter()
                .find(|m| m.file_name == id)
                .ok_or_else(|| CoreError::game("模组不存在"))?;
            let enable = m.disabled;
            zynova_mods::local::set_mod_enabled(&inst_dir, &m.file_name, enable)?;
            Ok(if enable {
                format!("已启用 {}", m.file_name.trim_end_matches(".disabled"))
            } else {
                format!("已禁用 {}", m.file_name)
            })
        }
        _ => Ok(String::new()),
    }
}

async fn do_add_authlib(
    ctx: &AppContext,
    address: &str,
    username: &str,
    password: &str,
) -> CoreResult<String> {
    // 直接走 authenticate：之前先拉一次服务器元数据再登录，多一个 RTT。
    let root = zynova_auth::authlib::normalize_server_root(address);
    let client = zynova_auth::AuthlibClient::new(
        ctx.http.raw().clone(),
        &root,
        ctx.accounts.client_token().to_string(),
    );
    let result = client.authenticate(username, password).await?;
    let row = ctx.accounts.add_authlib(&root, &result)?;
    if ctx.accounts.current_account()?.is_none() {
        ctx.accounts.set_current(&row.id)?;
    }
    Ok(row.username)
}

fn ui_ai_messages(ctx: &AppContext, conv_id: &str) -> Vec<zynova_ui::AiMessage> {
    ctx.conversations
        .history_window(conv_id, 60)
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.role != "system")
        .map(|m| zynova_ui::AiMessage {
            role: m.role.into(),
            content: m.content.unwrap_or_default().into(),
        })
        .collect()
}

const AI_SYSTEM_PROMPT: &str = "你是 ZyNova Rust（Android 上运行的 Minecraft 启动器）的内置助手。\
请用简洁的中文回答用户关于游戏安装、模组、资源包、账号、下载与启动器设置的问题。\
你不具备直接操作设备或安装文件的能力；如果用户要求执行操作，请给出清晰的步骤说明，不要声称已经完成。";

#[allow(clippy::too_many_arguments)]
async fn do_ai_turn(
    ctx: Arc<AppContext>,
    ui: slint::Weak<AppWindow>,
    conv_id: String,
    base_url: String,
    model: String,
    temperature: f32,
    max_iterations: u32,
    history_limit: usize,
    history_ui: Vec<zynova_ui::AiMessage>,
    cancel: CancellationToken,
) -> CoreResult<()> {
    let key_id = ctx.config.get().ai.api_key_id;
    let secrets = ctx.secrets.clone();
    let key_provider: zynova_ai::KeyProvider =
        Arc::new(move || secrets.get(&key_id).filter(|s| !s.is_empty()));
    let provider =
        zynova_ai::OpenAiCompatProvider::new(base_url, key_provider, ctx.http.raw().clone());
    let mut messages: Vec<zynova_ai::ChatMessage> =
        vec![zynova_ai::ChatMessage::system(AI_SYSTEM_PROMPT)];
    messages.extend(ctx.conversations.history_window(&conv_id, history_limit)?);
    let registry = zynova_ai::ToolRegistry::new();
    let agent_cfg = zynova_ai::AgentConfig {
        model,
        max_iterations,
        temperature: Some(temperature),
    };
    let mut assistant = String::new();
    let ui_weak = ui.clone();
    let base_ui = history_ui;
    let mut last_push = Instant::now() - Duration::from_secs(1);
    let result = zynova_ai::run_agent(
        &provider,
        &registry,
        &mut messages,
        &agent_cfg,
        &zynova_ai::PermissionMode::Deny,
        cancel,
        |event| {
            if let zynova_ai::AgentEvent::TextDelta(text) = event {
                assistant.push_str(&text);
                // 流式增量很密（每个 token 一条事件）：最多每 80ms 刷一次 UI，
                // 避免每个 token 都克隆历史 + 替换整个消息模型。
                let now = Instant::now();
                if now.duration_since(last_push) < Duration::from_millis(80) {
                    return;
                }
                last_push = now;
                let mut rows = base_ui.clone();
                if rows.len() > 60 {
                    rows.drain(0..rows.len() - 60);
                }
                rows.push(zynova_ui::AiMessage {
                    role: "assistant".into(),
                    content: assistant.clone().into(),
                });
                let weak = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_ai_messages(ModelRc::from(Rc::new(VecModel::from(rows))));
                    }
                });
            }
        },
    )
    .await;
    match result {
        Ok(()) => {
            if !assistant.is_empty() {
                ctx.conversations
                    .append(&conv_id, "assistant", &assistant, None)?;
            }
            Ok(())
        }
        Err(CoreError::Canceled) => Ok(()),
        Err(e) => Err(e),
    }
}

/// 应用一条设置（后台线程执行）：配置写盘 / 凭据写入 / CurseForge 客户端重建。
/// 返回是否改变了配置页显示值（需要刷新设置页行）。
fn apply_setting(ctx: &AppContext, key: &str, value: &str) -> bool {
    match key {
        "network.use_bmclapi_mirror" => {
            let next = !ctx.config.get().network.use_bmclapi_mirror;
            match ctx
                .config
                .update_with_backup(|c| c.network.use_bmclapi_mirror = next)
            {
                Ok(()) => toast(if next {
                    "已开启国内镜像"
                } else {
                    "已关闭国内镜像"
                }),
                Err(e) => toast(&format!("保存失败: {e}")),
            }
            true
        }
        "appearance.reduce_motion" => {
            let next = !ctx.config.get().appearance.reduce_motion;
            match ctx
                .config
                .update_with_backup(|c| c.appearance.reduce_motion = next)
            {
                Ok(()) => toast(if next {
                    "已开启减弱动效"
                } else {
                    "已关闭减弱动效"
                }),
                Err(e) => toast(&format!("保存失败: {e}")),
            }
            true
        }
        "download.concurrent_tasks" => {
            let current = ctx.config.get().download.concurrent_tasks;
            let next = if current >= 8 { 1 } else { current + 1 };
            match ctx
                .config
                .update_with_backup(|c| c.download.concurrent_tasks = next)
            {
                Ok(()) => toast(&format!("同时下载任务数：{next}（重启后生效）")),
                Err(e) => toast(&format!("保存失败: {e}")),
            }
            true
        }
        "download.max_retries" => {
            let current = ctx.config.get().download.max_retries;
            let next = if current >= 10 { 1 } else { current + 1 };
            match ctx
                .config
                .update_with_backup(|c| c.download.max_retries = next)
            {
                Ok(()) => toast(&format!("下载重试次数：{next}（重启后生效）")),
                Err(e) => toast(&format!("保存失败: {e}")),
            }
            true
        }
        "ai.base_url" => {
            if let Err(e) = ctx
                .config
                .update_with_backup(|c| c.ai.base_url = value.to_string())
            {
                toast(&format!("保存失败: {e}"));
            } else {
                toast("已保存");
            }
            false
        }
        "ai.api_key" => {
            let key_id = ctx.config.get().ai.api_key_id;
            match ctx.secrets.set(key_id.as_str(), value) {
                Ok(()) => toast("API Key 已保存（本地受保护文件）"),
                Err(e) => toast(&format!("保存失败: {e}")),
            }
            false
        }
        "curseforge.api_key" => {
            match ctx.secrets.set(CURSEFORGE_KEY_ID, value) {
                Ok(()) => {
                    let client =
                        zynova_mods::curseforge::CurseForgeClient::new((*ctx.http).clone())
                            .with_api_key(value.to_string());
                    *ctx.curseforge.lock() = Arc::new(client);
                    toast("CurseForge API Key 已保存");
                }
                Err(e) => toast(&format!("保存失败: {e}")),
            }
            false
        }
        _ => false,
    }
}

/// 设置合并写入：350ms 内的多次修改合并为一次写盘。
async fn run_settings_debounce(
    ctx: Arc<AppContext>,
    ui: slint::Weak<AppWindow>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<(String, String)>,
) {
    let mut pending: HashMap<String, String> = HashMap::new();
    loop {
        match tokio::time::timeout(Duration::from_millis(350), rx.recv()).await {
            Ok(Some((key, value))) => {
                pending.insert(key, value);
            }
            Ok(None) => break,
            Err(_) => {
                if pending.is_empty() {
                    continue;
                }
                let items: Vec<(String, String)> = pending.drain().collect();
                let mut refresh_rows = false;
                for (key, value) in items {
                    if apply_setting(&ctx, &key, &value) {
                        refresh_rows = true;
                    }
                }
                if refresh_rows {
                    ui_call(&ui, crate::refresh_settings);
                }
            }
        }
    }
}

// ===========================================================================
// 回调注册
// ===========================================================================

/// 注册全部业务回调并触发启动加载。必须在 UI 线程调用。
pub fn register(ui: &AppWindow, ctx: &Arc<AppContext>) {
    let ui_weak = ui.as_weak();

    // ---- 启动刷新 ----
    refresh_instances(ui, ctx);
    refresh_accounts(ui, ctx);
    refresh_versions(ui, ctx);
    refresh_files(ui, ctx);
    refresh_history(ui, ctx);
    ui.set_curseforge_api_key(
        ctx.secrets
            .get(CURSEFORGE_KEY_ID)
            .unwrap_or_default()
            .into(),
    );
    ui.set_curseforge_needs_key(!curseforge(ctx).has_api_key());

    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        tokio::spawn(async move {
            load_manifest(ctx, ui_weak).await;
        });
    }
    // 设置合并写入任务（UI 线程只把修改塞进 channel）
    if let Some(rx) = ctx.settings_rx.lock().take() {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        tokio::spawn(async move {
            run_settings_debounce(ctx, ui_weak, rx).await;
        });
    }

    // ---- 版本 ----
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_version_search_changed(move |text| {
            *ctx.version_filter.lock() = text.to_string();
            // 输入防抖：连续按键只让最后一次真正重建列表。
            let generation = ctx
                .version_search_gen
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                + 1;
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(120)).await;
                if ctx
                    .version_search_gen
                    .load(std::sync::atomic::Ordering::Relaxed)
                    != generation
                {
                    return;
                }
                ui_call(&ui_weak, move |ui| refresh_versions(ui, &ctx));
            });
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_version_type_changed(move |idx| {
            *ctx.version_type_filter.lock() = idx as u8;
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            ui_call(&ui_weak, move |ui| refresh_versions(ui, &ctx));
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_install_version(move |id| {
            let id = id.to_string();
            {
                let mut set = ctx.installing.lock();
                if !set.insert(id.clone()) {
                    toast("该版本正在安装中…");
                    return;
                }
            }
            toast(&format!("开始安装 {id}"));
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                let res = do_install_version(ctx.clone(), id.clone()).await;
                ctx.installing.lock().remove(&id);
                match res {
                    Ok(()) => {
                        toast(&format!("{id} 下载任务已创建，实例已建立"));
                        invalidate_installed_cache(&ctx);
                        ui_call(&ui_weak, move |ui| {
                            refresh_instances(ui, &ctx);
                            refresh_versions(ui, &ctx);
                        });
                    }
                    Err(e) => toast(&format!("安装 {id} 失败: {e}")),
                }
            });
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_launch_instance(move |name| {
            let name = name.to_string();
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                match do_launch(ctx.clone(), name).await {
                    Ok(()) => ui_call(&ui_weak, move |ui| refresh_instances(ui, &ctx)),
                    Err(e) => toast(&format!("启动失败: {e}")),
                }
            });
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_delete_instance(move |id| {
            let id = id.to_string();
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                match ctx.instances.delete(&id).await {
                    Ok(()) => {
                        toast("实例已删除");
                        ui_call(&ui_weak, move |ui| refresh_instances(ui, &ctx));
                    }
                    Err(e) => toast(&format!("删除失败: {e}")),
                }
            });
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_new_instance(move || {
            // 用最新已安装版本的 JSON 创建一个默认实例
            let vdir = versions_dir(&ctx);
            let installed: Vec<String> = ctx
                .instances
                .list()
                .unwrap_or_default()
                .into_iter()
                .map(|r| r.game_version)
                .collect();
            let mut versions: Vec<String> = std::fs::read_dir(&vdir)
                .map(|rd| {
                    rd.flatten()
                        .filter(|e| e.path().is_dir())
                        .filter_map(|e| e.file_name().to_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            versions.sort();
            let Some(version) = versions
                .iter()
                .find(|v| !installed.contains(v))
                .cloned()
                .or_else(|| versions.last().cloned())
            else {
                toast("还没有已安装的版本，请先到版本管理安装");
                return;
            };
            let name = unique_instance_name(&ctx, &version);
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                match ctx
                    .instances
                    .create(CreateRequest {
                        name,
                        game_version: version,
                        loader: "vanilla".to_string(),
                        loader_version: None,
                        java_major: None,
                        notes: String::new(),
                    })
                    .await
                {
                    Ok(row) => {
                        toast(&format!("已创建实例 {}", row.name));
                        invalidate_installed_cache(&ctx);
                        ui_call(&ui_weak, move |ui| refresh_instances(ui, &ctx));
                    }
                    Err(e) => toast(&format!("创建实例失败: {e}")),
                }
            });
        });
    }

    // ---- 资源搜索 / 安装 ----
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_search_submitted(move |page, query| {
            let query = query.trim().to_string();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_resource_search(query.clone().into());
                ui.set_curseforge_needs_key(false);
            }
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                match do_search(&ctx, page, &query).await {
                    Ok(rows) => {
                        let needs_key = page == 5 && !curseforge(&ctx).has_api_key();
                        // 图标预载任务：先行渲染列表，图标逐个异步回填
                        let jobs: Vec<(usize, String)> = rows
                            .iter()
                            .enumerate()
                            .filter_map(|(i, r)| {
                                r.icon_url
                                    .as_ref()
                                    .filter(|u| !u.is_empty())
                                    .map(|u| (i, u.clone()))
                            })
                            .collect();
                        ui_call(&ui_weak, move |ui| {
                            if needs_key {
                                ui.set_curseforge_needs_key(true);
                            }
                            // slint 结构体（含 Image）只在 UI 线程构建
                            let items: Vec<zynova_ui::ResourceItem> = rows
                                .iter()
                                .map(|r| zynova_ui::ResourceItem {
                                    id: r.id.clone().into(),
                                    title: r.title.clone().into(),
                                    subtitle: r.subtitle.clone().into(),
                                    downloads: r.downloads.clone().into(),
                                    icon_hint: r.icon_hint.clone().into(),
                                    icon: slint::Image::default(),
                                    has_icon: false,
                                    toggle: r.toggle,
                                })
                                .collect();
                            let model = Rc::new(VecModel::from(items));
                            RESOURCE_MODEL.with(|cell| {
                                *cell.borrow_mut() = Some(model.clone());
                            });
                            ui.set_resource_items(ModelRc::from(model));
                        });
                        if !jobs.is_empty() {
                            tokio::spawn(async move {
                                for (idx, url) in jobs {
                                    let entry = if let Some(hit) = icon_cache_get(&url) {
                                        hit
                                    } else {
                                        let bytes = match ctx.http.raw().get(&url).send().await {
                                            Ok(r) => r,
                                            Err(_) => continue,
                                        };
                                        let body = match bytes.bytes().await {
                                            Ok(b) => b.to_vec(),
                                            Err(_) => continue,
                                        };
                                        let Some(rgba) = decode_icon(&body) else {
                                            continue;
                                        };
                                        icon_cache_put(&url, rgba.clone());
                                        rgba
                                    };
                                    ui_call(&ui_weak, move |ui| {
                                        let _ = ui;
                                        set_resource_icon(idx, &entry);
                                    });
                                }
                            });
                        }
                    }
                    Err(e) => toast(&format!("搜索失败: {e}")),
                }
            });
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_install_resource(move |page, id| {
            let id = id.to_string();
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                match do_install_resource(&ctx, page, &id).await {
                    Ok(msg) => {
                        if !msg.is_empty() {
                            toast(&msg);
                        }
                        if page == 6 {
                            if let Ok(rows) = do_search(&ctx, 6, "").await {
                                ui_call(&ui_weak, move |ui| {
                                    let items: Vec<zynova_ui::ResourceItem> = rows
                                        .iter()
                                        .map(|r| zynova_ui::ResourceItem {
                                            id: r.id.clone().into(),
                                            title: r.title.clone().into(),
                                            subtitle: r.subtitle.clone().into(),
                                            downloads: r.downloads.clone().into(),
                                            icon_hint: r.icon_hint.clone().into(),
                                            icon: slint::Image::default(),
                                            has_icon: false,
                                            toggle: r.toggle,
                                        })
                                        .collect();
                                    let model = Rc::new(VecModel::from(items));
                                    RESOURCE_MODEL.with(|cell| {
                                        *cell.borrow_mut() = Some(model.clone());
                                    });
                                    ui.set_resource_items(ModelRc::from(model));
                                });
                            }
                        }
                    }
                    Err(e) => toast(&format!("操作失败: {e}")),
                }
            });
        });
    }

    // ---- 文件管理 ----
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_files_open(move |name| {
            let base = ctx.files_path.lock().clone();
            match zynova_core::safe_path::ensure_within(&base, std::path::Path::new(&name)) {
                Ok(p) => {
                    if p.is_dir() {
                        *ctx.files_path.lock() = p;
                        if let Some(ui) = ui_weak.upgrade() {
                            refresh_files(&ui, &ctx);
                        }
                    } else {
                        toast("该文件暂不支持预览");
                    }
                }
                Err(e) => toast(&format!("路径非法: {e}")),
            }
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_files_up(move || {
            let base = ctx.files_path.lock().clone();
            let root = ctx.paths.games_dir();
            if base == root {
                toast("已经到达游戏目录顶层");
                return;
            }
            if let Some(parent) = base.parent() {
                if parent.starts_with(&root) || parent == root {
                    *ctx.files_path.lock() = parent.to_path_buf();
                    if let Some(ui) = ui_weak.upgrade() {
                        refresh_files(&ui, &ctx);
                    }
                }
            }
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_files_delete(move |name| {
            let base = ctx.files_path.lock().clone();
            match zynova_core::safe_path::ensure_within(&base, std::path::Path::new(&name)) {
                Ok(p) => {
                    let res = if p.is_dir() {
                        std::fs::remove_dir_all(&p)
                    } else {
                        std::fs::remove_file(&p)
                    };
                    match res {
                        Ok(()) => {
                            toast("已删除");
                            if let Some(ui) = ui_weak.upgrade() {
                                refresh_files(&ui, &ctx);
                            }
                        }
                        Err(e) => toast(&format!("删除失败: {e}")),
                    }
                }
                Err(e) => toast(&format!("路径非法: {e}")),
            }
        });
    }

    // ---- 账号 ----
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_account_switch(move |name| {
            let rows = ctx.accounts.list_accounts().unwrap_or_default();
            match rows.iter().find(|a| a.username == name.as_str()) {
                Some(row) => match ctx.accounts.set_current(&row.id) {
                    Ok(()) => {
                        toast(&format!("已切换到 {}", row.username));
                        if let Some(ui) = ui_weak.upgrade() {
                            refresh_accounts(&ui, &ctx);
                        }
                    }
                    Err(e) => toast(&format!("切换失败: {e}")),
                },
                None => toast("账号不存在"),
            }
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_account_add_offline(move |name| {
            let name = name.trim().to_string();
            if name.is_empty() {
                toast("请输入离线昵称");
                return;
            }
            match ctx.accounts.add_offline(&name) {
                Ok(row) => {
                    if ctx.accounts.current_account().ok().flatten().is_none() {
                        let _ = ctx.accounts.set_current(&row.id);
                    }
                    toast(&format!("已添加离线账号 {}", row.username));
                    if let Some(ui) = ui_weak.upgrade() {
                        refresh_accounts(&ui, &ctx);
                    }
                }
                Err(e) => toast(&format!("添加失败: {e}")),
            }
        });
    }
    {
        ui.on_account_add_microsoft(move || {
            toast("正版（微软）登录在 v0.1 暂未开放，登录逻辑已在模块中就绪");
        });
    }
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_account_add_authlib(move |address| {
            let address = address.trim().to_string();
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let username = ui.get_authlib_user().to_string();
            let password = ui.get_authlib_pass().to_string();
            if address.is_empty() || username.is_empty() || password.is_empty() {
                toast("请填写服务器地址、账号和密码");
                return;
            }
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                match do_add_authlib(&ctx, &address, &username, &password).await {
                    Ok(user) => {
                        toast(&format!("已登录第三方账号 {user}"));
                        ui_call(&ui_weak, move |ui| {
                            refresh_accounts(ui, &ctx);
                            ui.set_authlib_pass("".into());
                        });
                    }
                    Err(e) => toast(&format!("第三方登录失败: {e}")),
                }
            });
        });
    }

    // ---- AI ----
    {
        let ctx = ctx.clone();
        let ui_weak = ui_weak.clone();
        ui.on_ai_send(move |text| {
            let text = text.trim().to_string();
            if text.is_empty() {
                return;
            }
            let cfg = ctx.config.get();
            if !cfg.ai.enabled {
                toast("AI 助手已关闭");
                return;
            }
            let conv_id = {
                let mut guard = ctx.ai_conversation.lock();
                if guard.is_none() {
                    match ctx.conversations.create("默认会话") {
                        Ok(id) => *guard = Some(id),
                        Err(e) => {
                            toast(&format!("创建会话失败: {e}"));
                            return;
                        }
                    }
                }
                guard.clone().unwrap_or_default()
            };
            if let Err(e) = ctx.conversations.append(&conv_id, "user", &text, None) {
                toast(&format!("保存消息失败: {e}"));
                return;
            }
            let history = ui_ai_messages(&ctx, &conv_id);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_ai_messages(ModelRc::from(Rc::new(VecModel::from(history.clone()))));
                ui.set_ai_busy(true);
                ui.set_ai_input("".into());
            }
            let cancel = CancellationToken::new();
            *ctx.ai_cancel.lock() = Some(cancel.clone());
            let ctx = ctx.clone();
            let ui_weak = ui_weak.clone();
            tokio::spawn(async move {
                let base_url = cfg.ai.base_url.clone();
                let model = cfg.ai.model.clone();
                let temperature = cfg.ai.temperature;
                let max_iterations = cfg.ai.max_tool_iterations;
                let history_limit = cfg.ai.history_limit as usize;
                let conv = conv_id.clone();
                let res = do_ai_turn(
                    ctx.clone(),
                    ui_weak.clone(),
                    conv_id.clone(),
                    base_url,
                    model,
                    temperature,
                    max_iterations,
                    history_limit,
                    history,
                    cancel,
                )
                .await;
                if let Err(e) = res {
                    toast(&format!("AI 请求失败: {e}"));
                }
                ctx.ai_cancel.lock().take();
                let ctx2 = ctx.clone();
                ui_call(&ui_weak, move |ui| {
                    ui.set_ai_busy(false);
                    ui.set_ai_messages(ModelRc::from(Rc::new(VecModel::from(ui_ai_messages(
                        &ctx2, &conv,
                    )))));
                });
            });
        });
    }
    {
        let ctx = ctx.clone();
        ui.on_ai_stop(move || {
            if let Some(t) = ctx.ai_cancel.lock().take() {
                t.cancel();
                toast("已停止生成");
            }
        });
    }

    // ---- 检查更新 ----
    {
        let ctx = ctx.clone();
        ui.on_check_update(move || {
            let ctx = ctx.clone();
            tokio::spawn(async move {
                match ctx.update.check_for_update(true).await {
                    Ok(Some(release)) => {
                        let dest = ctx.paths.cache_dir().join("updates");
                        match ctx
                            .update
                            .enqueue_apk_download(&ctx.engine, &release, &dest)
                        {
                            Ok(_) => toast(&format!(
                                "发现新版本 {}，APK 已加入下载中心",
                                release.version()
                            )),
                            Err(_) => toast(&format!(
                                "发现新版本 {}，但该 Release 没有 APK 附件",
                                release.version()
                            )),
                        }
                    }
                    Ok(None) => toast("已是最新版本"),
                    Err(e) => toast(&format!("检查更新失败: {e}")),
                }
            });
        });
    }
}

/// 由 lib.rs 的 run 在 UI 线程调用：把全局 ctx 注入后注册。
pub fn register_global(ui: &AppWindow) {
    if let Some(ctx) = global_ctx() {
        register(ui, &ctx);
    }
}

#[cfg(test)]
mod perf_tests {
    use super::*;
    use std::time::Instant;

    /// 基准：构建 1000 个下载任务行的耗时（每次 UI 刷新都要做的格式化工作）。
    /// 旧实现：空闲时每秒 1 次 + 每个下载事件 1 次；新实现：最多每 300ms 合并 1 次，
    /// 空闲 0 次。`cargo test -p zynova-app perf -- --nocapture` 查看实测值。
    #[test]
    fn perf_build_1000_task_rows() {
        let mut rows = Vec::with_capacity(1000);
        let start = Instant::now();
        for i in 0..1000u64 {
            let t = zynova_download::TaskView {
                id: uuid::Uuid::new_v4(),
                name: format!("library org.example:mod-{i}:1.0.0"),
                state: zynova_download::TaskState::Running,
                downloaded: i * 1024 * 1024,
                total: Some(50 * 1024 * 1024),
                speed_bps: 1_500_000.0,
            };
            rows.push(zynova_ui::DownloadTask {
                id: i as i32,
                name: t.name.clone().into(),
                state: "下载中".into(),
                progress: t
                    .total
                    .map(|x| t.downloaded as f32 / x as f32)
                    .unwrap_or(0.0),
                downloaded: zynova_core::human_size(t.downloaded).into(),
                total: t
                    .total
                    .map(zynova_core::human_size)
                    .unwrap_or_default()
                    .into(),
                speed: zynova_core::human_speed(t.speed_bps).into(),
            });
        }
        let elapsed = start.elapsed();
        println!("PERF build_task_rows x1000: {:?} (per refresh)", elapsed);
        assert_eq!(rows.len(), 1000);
        // 上限只防回归，不是性能目标
        assert!(elapsed.as_secs() < 1);
    }

    /// 基准：700 条版本清单过滤 + 构建 UI 行（每次搜索按键触发）。
    #[test]
    fn perf_filter_700_versions() {
        let manifest_text = {
            let mut s =
                String::from(r#"{"latest":{"release":"1.20.1","snapshot":"24w33a"},"versions":["#);
            for i in 0..700 {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&format!(
                    r#"{{"id":"1.20.{i}","type":"release","url":"https://example.com/{i}.json","releaseTime":"2023-06-12T13:25:51+00:00"}}"#
                ));
            }
            s.push_str("]}");
            s
        };
        let manifest = zynova_game::manifest::parse_manifest(&manifest_text).unwrap();
        let filter = "1.20.1";
        let start = Instant::now();
        let mut items: Vec<zynova_ui::VersionEntry> = manifest
            .versions
            .iter()
            .filter(|v| v.id.to_lowercase().contains(filter))
            .map(|v| zynova_ui::VersionEntry {
                id: v.id.clone().into(),
                r#type: version_type_label(v.kind).into(),
                release_time: v.release_time.chars().take(10).collect::<String>().into(),
                installed: false,
            })
            .collect();
        items.truncate(500);
        let elapsed = start.elapsed();
        println!(
            "PERF filter_versions x700 -> {} rows: {:?}",
            items.len(),
            elapsed
        );
        assert!(!items.is_empty());
        assert!(elapsed.as_secs() < 1);
    }
}

#[cfg(test)]
mod perf_tests_extra {
    use super::*;
    use std::time::Instant;

    /// 基准：版本列表“已安装”判定的 700 次磁盘 stat（旧实现每次搜索按键都做）
    /// vs 缓存 HashSet 查找（新实现）。
    #[test]
    fn perf_installed_check_700_versions() {
        let tmp = std::env::temp_dir().join(format!("zynova-perf-{}", std::process::id()));
        let vdir = tmp.join("versions");
        let _ = std::fs::create_dir_all(&vdir);
        let start = Instant::now();
        for i in 0..700 {
            let _ = vdir
                .join(format!("v{i}"))
                .join(format!("v{i}.json"))
                .exists();
        }
        let uncached = start.elapsed();
        let set: HashSet<String> = (0..700).map(|i| format!("v{i}")).collect();
        let start = Instant::now();
        for i in 0..700 {
            let _ = set.contains(&format!("v{i}"));
        }
        let cached = start.elapsed();
        println!(
            "PERF installed_check x700: fs_stat={:?} cached_set={:?}",
            uncached, cached
        );
        assert_eq!(set.len(), 700);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
