// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 下载引擎核心：调度器、分段下载、续传、校验与生命周期管理。

use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{broadcast, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use uuid::Uuid;
use zynova_core::{human_size, now_millis, CoreError, CoreResult};
use zynova_network::{HttpClient, MirrorRegistry, RetryPolicy};
use zynova_storage::{Database, DownloadRow};

use crate::events::{DownloadEvent, Progress, TaskState};
use crate::spec::{TaskId, TaskSpec};

/// 引擎运行参数。
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// 同时进行的任务数。
    pub concurrent_tasks: usize,
    /// 单任务最大重试次数。
    pub max_retries: u32,
    /// 单文件最大分段数。
    pub max_segments: usize,
    /// 小于该大小不分段（字节）。
    pub segment_min_bytes: u64,
    /// 完成后是否做 SHA-1 校验。
    pub verify_hash: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            concurrent_tasks: 3,
            max_retries: 5,
            max_segments: 8,
            segment_min_bytes: 8 * 1024 * 1024,
            verify_hash: true,
        }
    }
}

/// 任务在 UI 里的展示视图。
#[derive(Debug, Clone)]
pub struct TaskView {
    pub id: TaskId,
    pub name: String,
    pub state: TaskState,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed_bps: f64,
}

/// 受限任务快照（见 [`DownloadEngine::snapshot`]）。
#[derive(Debug, Clone)]
pub struct TaskSnapshot {
    /// 前若干条任务行。
    pub tasks: Vec<TaskView>,
    /// 任务总数（队列 + 运行 + 暂停）。
    pub total: usize,
    /// 运行中任务数。
    pub running: usize,
    /// 运行中任务的最大速度（字节/秒）。
    pub max_speed_bps: f64,
}

struct QueueEntry {
    spec: TaskSpec,
    seq: u64,
}

impl PartialEq for QueueEntry {
    fn eq(&self, other: &Self) -> bool {
        self.spec.id == other.spec.id
    }
}
impl Eq for QueueEntry {}
impl PartialOrd for QueueEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for QueueEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // 二叉堆是最大堆：先弹高优先级；同优先级先入队先出。
        self.spec
            .priority
            .cmp(&other.spec.priority)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

struct RunningTask {
    spec: TaskSpec,
    token: Arc<CancellationToken>,
    pause_requested: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
}

#[derive(Debug, Clone)]
struct PausedEntry {
    spec: TaskSpec,
    progress: Progress,
}

#[derive(Default)]
struct Inner {
    queue: BinaryHeap<QueueEntry>,
    running: HashMap<TaskId, RunningTask>,
    paused: HashMap<TaskId, PausedEntry>,
}

enum FinalOutcome {
    Completed(u64),
    Paused,
    Canceled,
    Failed(String),
}

/// 统一下载引擎。在 tokio 运行时内创建。
pub struct DownloadEngine {
    client: Arc<HttpClient>,
    db: Arc<Database>,
    cfg: EngineConfig,
    retry_policy: RetryPolicy,
    inner: Mutex<Inner>,
    sem: Arc<Semaphore>,
    notify: Arc<tokio::sync::Notify>,
    event_tx: broadcast::Sender<DownloadEvent>,
    mirrors: parking_lot::RwLock<Option<Arc<MirrorRegistry>>>,
    seq: AtomicU64,
}

impl DownloadEngine {
    /// 创建引擎并启动调度器。`db` 用于任务持久化（重启恢复）。
    pub fn new(client: Arc<HttpClient>, db: Arc<Database>, cfg: EngineConfig) -> Arc<Self> {
        let retry_policy = RetryPolicy {
            max_retries: cfg.max_retries,
            base_delay_ms: 500,
            max_delay_ms: 15_000,
        };
        let (event_tx, _) = broadcast::channel(1024);
        let sem = Arc::new(Semaphore::new(cfg.concurrent_tasks.max(1)));
        let engine = Arc::new(Self {
            client,
            db,
            cfg,
            retry_policy,
            inner: Mutex::new(Inner::default()),
            sem,
            notify: Arc::new(tokio::sync::Notify::new()),
            event_tx,
            mirrors: parking_lot::RwLock::new(None),
            seq: AtomicU64::new(0),
        });
        engine.restore_from_history();
        tokio::spawn(engine.clone().supervisor_loop());
        engine
    }

    /// 挂上镜像注册表（可选；用于多源健康度排序）。
    pub fn set_mirror_registry(&self, registry: Arc<MirrorRegistry>) {
        *self.mirrors.write() = Some(registry);
    }

    /// 订阅下载事件流。
    pub fn subscribe(&self) -> broadcast::Receiver<DownloadEvent> {
        self.event_tx.subscribe()
    }

    /// 入队一个任务并持久化历史。
    pub fn enqueue(&self, spec: TaskSpec) -> TaskId {
        let id = spec.id;
        let url = spec.sources.first().cloned().unwrap_or_default();
        let dest = spec.dest.display().to_string();
        self.push_to_queue(spec.clone());
        let _ = self.db.record_download_started(
            &id.to_string(),
            &spec.name,
            &url,
            &dest,
            spec.expected_size,
            spec.sha1.as_deref(),
            now_millis(),
        );
        id
    }

    /// 批量入队：一次事务写库（安装版本时一次几百到上千个任务），
    /// 避免逐条自动提交；其余行为与 [`Self::enqueue`] 等价。
    pub fn enqueue_many(&self, specs: Vec<TaskSpec>) -> Vec<TaskId> {
        if specs.is_empty() {
            return Vec::new();
        }
        let now = now_millis();
        {
            let mut inner = self.inner.lock();
            for spec in &specs {
                inner.queue.push(QueueEntry {
                    spec: spec.clone(),
                    seq: self.seq.fetch_add(1, Ordering::Relaxed),
                });
            }
        }
        let rows: Vec<zynova_storage::DownloadStart> = specs
            .iter()
            .map(|spec| zynova_storage::DownloadStart {
                id: spec.id.to_string(),
                name: spec.name.clone(),
                url: spec.sources.first().cloned().unwrap_or_default(),
                dest: spec.dest.display().to_string(),
                size: spec.expected_size,
                sha1: spec.sha1.clone(),
                created_at: now,
            })
            .collect();
        let _ = self.db.record_downloads_started(&rows);
        let ids: Vec<TaskId> = specs.iter().map(|s| s.id).collect();
        for spec in specs {
            let _ = self.event_tx.send(DownloadEvent::Queued { id: spec.id });
        }
        self.notify.notify_one();
        ids
    }

    /// 暂停任务（队列内直接摘除；运行中的在数据块边界停下）。
    pub fn pause(&self, id: TaskId) -> bool {
        let mut inner = self.inner.lock();
        if let Some(entry) = remove_from_queue(&mut inner.queue, id) {
            inner.paused.insert(
                id,
                PausedEntry {
                    spec: entry.spec,
                    progress: Progress::default(),
                },
            );
            let _ =
                self.db
                    .set_download_status(&id.to_string(), "paused", None, None, now_millis());
            let _ = self.event_tx.send(DownloadEvent::Paused { id });
            return true;
        }
        if let Some(task) = inner.running.get(&id) {
            task.pause_requested.store(true, Ordering::Relaxed);
            task.token.cancel();
            return true;
        }
        false
    }

    /// 恢复暂停的任务（断点续传）。
    pub fn resume(&self, id: TaskId) -> bool {
        let spec = {
            let mut inner = self.inner.lock();
            inner.paused.remove(&id).map(|p| p.spec)
        };
        match spec {
            Some(spec) => {
                let _ = self.db.set_download_status(
                    &id.to_string(),
                    "queued",
                    None,
                    None,
                    now_millis(),
                );
                self.push_to_queue(spec);
                true
            }
            None => false,
        }
    }

    /// 取消任务：运行中的立即停止并清理临时文件；队列/暂停中的直接移除。
    pub fn cancel(&self, id: TaskId) -> bool {
        let token = {
            let inner = self.inner.lock();
            inner.running.get(&id).map(|t| t.token.clone())
        };
        if let Some(token) = token {
            token.cancel();
            return true;
        }
        let removed = {
            let mut inner = self.inner.lock();
            match remove_from_queue(&mut inner.queue, id) {
                Some(entry) => Some(entry.spec),
                None => inner.paused.remove(&id).map(|p| p.spec),
            }
        };
        if let Some(spec) = removed {
            self.cleanup_part_files(&spec);
            let _ =
                self.db
                    .set_download_status(&id.to_string(), "canceled", None, None, now_millis());
            let _ = self.event_tx.send(DownloadEvent::Canceled { id });
            return true;
        }
        false
    }

    /// 当前活跃任务列表（含队列 / 运行 / 暂停）。
    pub fn list(&self) -> Vec<TaskView> {
        let inner = self.inner.lock();
        let mut out = Vec::new();
        for e in inner.queue.iter() {
            out.push(TaskView {
                id: e.spec.id,
                name: e.spec.name.clone(),
                state: TaskState::Queued,
                downloaded: 0,
                total: e.spec.expected_size,
                speed_bps: 0.0,
            });
        }
        for t in inner.running.values() {
            let p = t.progress.lock().clone();
            out.push(TaskView {
                id: t.spec.id,
                name: t.spec.name.clone(),
                state: TaskState::Running,
                downloaded: p.downloaded,
                total: p.total,
                speed_bps: p.speed_bps,
            });
        }
        for p in inner.paused.values() {
            out.push(TaskView {
                id: p.spec.id,
                name: p.spec.name.clone(),
                state: TaskState::Paused,
                downloaded: p.progress.downloaded,
                total: p.progress.total,
                speed_bps: 0.0,
            });
        }
        out
    }

    /// 受限任务快照（UI 刷新用）：只构造前 `limit` 个任务行 + 总数 / 运行统计。
    ///
    /// 安装版本时可能一下排队上千个任务；UI 每 300ms 刷新一次，若每次都克隆
    /// 全部任务名、构建全部行，开销与排队数成正比。这里只保留前 `limit` 行。
    pub fn snapshot(&self, limit: usize) -> TaskSnapshot {
        let inner = self.inner.lock();
        let total = inner.queue.len() + inner.running.len() + inner.paused.len();
        let mut running = 0usize;
        let mut max_speed = 0.0f64;
        for t in inner.running.values() {
            running += 1;
            let p = t.progress.lock();
            if p.speed_bps > max_speed {
                max_speed = p.speed_bps;
            }
        }
        let mut tasks = Vec::with_capacity(limit.min(total));
        // 顺序：运行中 → 暂停 → 排队（让用户先看到正在动的任务）
        for t in inner.running.values().take(limit) {
            let p = t.progress.lock().clone();
            tasks.push(TaskView {
                id: t.spec.id,
                name: t.spec.name.clone(),
                state: TaskState::Running,
                downloaded: p.downloaded,
                total: p.total,
                speed_bps: p.speed_bps,
            });
        }
        if tasks.len() < limit {
            for p in inner.paused.values().take(limit - tasks.len()) {
                tasks.push(TaskView {
                    id: p.spec.id,
                    name: p.spec.name.clone(),
                    state: TaskState::Paused,
                    downloaded: p.progress.downloaded,
                    total: p.progress.total,
                    speed_bps: 0.0,
                });
            }
        }
        if tasks.len() < limit {
            for e in inner.queue.iter().take(limit - tasks.len()) {
                tasks.push(TaskView {
                    id: e.spec.id,
                    name: e.spec.name.clone(),
                    state: TaskState::Queued,
                    downloaded: 0,
                    total: e.spec.expected_size,
                    speed_bps: 0.0,
                });
            }
        }
        TaskSnapshot {
            tasks,
            total,
            running,
            max_speed_bps: max_speed,
        }
    }

    /// 下载历史（持久化）。
    pub fn history(&self, limit: u32) -> CoreResult<Vec<DownloadRow>> {
        self.db.download_history(limit)
    }

    // ---------- 内部实现 ----------

    fn push_to_queue(&self, spec: TaskSpec) {
        {
            let mut inner = self.inner.lock();
            inner.queue.push(QueueEntry {
                spec: spec.clone(),
                seq: self.seq.fetch_add(1, Ordering::Relaxed),
            });
        }
        let _ = self.event_tx.send(DownloadEvent::Queued { id: spec.id });
        self.notify.notify_one();
    }

    fn restore_from_history(&self) {
        let rows = match self.db.unfinished_downloads() {
            Ok(rows) => rows,
            Err(e) => {
                warn!("读取下载历史失败，跳过恢复: {e}");
                return;
            }
        };
        if rows.is_empty() {
            return;
        }
        for row in rows {
            let id = Uuid::parse_str(&row.id).unwrap_or_else(|_| Uuid::new_v4());
            let spec = TaskSpec {
                id,
                name: row.name,
                sources: vec![row.url],
                dest: PathBuf::from(&row.dest),
                expected_size: row.size,
                sha1: row.sha1,
                priority: crate::spec::Priority::Normal,
                tag: None,
            };
            if row.status == "paused" {
                self.inner.lock().paused.insert(
                    id,
                    PausedEntry {
                        spec: spec.clone(),
                        progress: Progress::default(),
                    },
                );
            } else {
                self.push_to_queue(spec);
            }
        }
        info!("从历史恢复 {} 个未完成下载任务", {
            let inner = self.inner.lock();
            inner.queue.len() + inner.paused.len()
        });
        self.notify.notify_one();
    }

    async fn supervisor_loop(self: Arc<Self>) {
        loop {
            let permit = self
                .sem
                .clone()
                .acquire_owned()
                .await
                .expect("信号量不应关闭");
            let entry = self.inner.lock().queue.pop();
            match entry {
                Some(e) => {
                    let engine = self.clone();
                    let _task = tokio::spawn(engine.worker(e.spec, permit));
                }
                None => {
                    drop(permit);
                    self.notify.notified().await;
                }
            }
        }
    }

    async fn worker(self: Arc<Self>, spec: TaskSpec, permit: OwnedSemaphorePermit) {
        let id = spec.id;
        let id_s = id.to_string();
        let token = Arc::new(CancellationToken::new());
        let pause_requested = Arc::new(AtomicBool::new(false));
        let progress_cell = Arc::new(Mutex::new(Progress::default()));
        {
            self.inner.lock().running.insert(
                id,
                RunningTask {
                    spec: spec.clone(),
                    token: token.clone(),
                    pause_requested: pause_requested.clone(),
                    progress: progress_cell.clone(),
                },
            );
        }
        let _ = self.event_tx.send(DownloadEvent::Started { id });
        let _ = self
            .db
            .set_download_status(&id_s, "running", None, None, now_millis());

        if let Err(e) = self.check_disk_space(&spec) {
            self.finish_failed(&spec, &e.to_string());
            return;
        }

        let mut attempt: u32 = 0;
        let outcome: FinalOutcome;
        loop {
            match self.download_once(&spec, &token, &progress_cell).await {
                Ok(()) => match self.verify_and_commit(&spec).await {
                    Ok(size) => {
                        outcome = FinalOutcome::Completed(size);
                        break;
                    }
                    Err(e) => {
                        // 校验失败：临时文件内容不可信，清掉重来
                        self.cleanup_part_files(&spec);
                        attempt += 1;
                        if attempt > self.cfg.max_retries {
                            outcome = FinalOutcome::Failed(e.to_string());
                            break;
                        }
                        self.mark_retrying(&id_s, id, attempt, &e.to_string());
                        tokio::time::sleep(self.retry_policy.delay_for(attempt - 1)).await;
                    }
                },
                Err(e) => {
                    if token.is_cancelled() || matches!(e, CoreError::Canceled) {
                        outcome = if pause_requested.load(Ordering::Relaxed) {
                            FinalOutcome::Paused
                        } else {
                            FinalOutcome::Canceled
                        };
                        break;
                    }
                    attempt += 1;
                    if attempt > self.cfg.max_retries {
                        outcome = FinalOutcome::Failed(e.to_string());
                        break;
                    }
                    self.mark_retrying(&id_s, id, attempt, &e.to_string());
                    tokio::time::sleep(self.retry_policy.delay_for(attempt - 1)).await;
                }
            }
        }
        drop(permit);
        match outcome {
            FinalOutcome::Completed(size) => self.finish_completed(&spec, size),
            FinalOutcome::Paused => self.finish_paused(&spec, &progress_cell),
            FinalOutcome::Canceled => self.finish_canceled(&spec),
            FinalOutcome::Failed(reason) => self.finish_failed(&spec, &reason),
        }
    }

    fn mark_retrying(&self, id_s: &str, id: TaskId, attempt: u32, reason: &str) {
        warn!(task = %id_s, attempt, reason, "下载失败，准备重试");
        let _ = self
            .db
            .set_download_status(id_s, "retrying", Some(reason), None, now_millis());
        let _ = self.event_tx.send(DownloadEvent::Retrying {
            id,
            attempt,
            reason: reason.to_string(),
        });
    }

    fn finish_completed(&self, spec: &TaskSpec, size: u64) {
        {
            self.inner.lock().running.remove(&spec.id);
        }
        let _ = self.db.set_download_status(
            &spec.id.to_string(),
            "completed",
            None,
            Some(size),
            now_millis(),
        );
        let _ = self.event_tx.send(DownloadEvent::Completed { id: spec.id });
        info!(task = %spec.id, size, "下载完成");
    }

    fn finish_paused(&self, spec: &TaskSpec, progress_cell: &Arc<Mutex<Progress>>) {
        let progress = progress_cell.lock().clone();
        {
            let mut inner = self.inner.lock();
            inner.running.remove(&spec.id);
            inner.paused.insert(
                spec.id,
                PausedEntry {
                    spec: spec.clone(),
                    progress,
                },
            );
        }
        let _ =
            self.db
                .set_download_status(&spec.id.to_string(), "paused", None, None, now_millis());
        let _ = self.event_tx.send(DownloadEvent::Paused { id: spec.id });
        info!(task = %spec.id, "下载已暂停");
    }

    fn finish_canceled(&self, spec: &TaskSpec) {
        self.cleanup_part_files(spec);
        {
            self.inner.lock().running.remove(&spec.id);
        }
        let _ =
            self.db
                .set_download_status(&spec.id.to_string(), "canceled", None, None, now_millis());
        let _ = self.event_tx.send(DownloadEvent::Canceled { id: spec.id });
        info!(task = %spec.id, "下载已取消");
    }

    fn finish_failed(&self, spec: &TaskSpec, reason: &str) {
        {
            self.inner.lock().running.remove(&spec.id);
        }
        // 失败保留 .part，供用户之后重新入队时断点续传
        let _ = self.db.set_download_status(
            &spec.id.to_string(),
            "failed",
            Some(reason),
            None,
            now_millis(),
        );
        let _ = self.event_tx.send(DownloadEvent::Failed {
            id: spec.id,
            reason: reason.to_string(),
        });
        warn!(task = %spec.id, reason, "下载失败");
    }

    fn check_disk_space(&self, spec: &TaskSpec) -> CoreResult<()> {
        let Some(size) = spec.expected_size else {
            return Ok(());
        };
        let mut probe_dir = spec
            .dest
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        while !probe_dir.exists() && probe_dir.parent().is_some() {
            probe_dir.pop();
        }
        let free = fs2::available_space(&probe_dir)
            .map_err(|e| CoreError::download(format!("无法检查磁盘空间: {e}")))?;
        let needed = size + size / 10;
        if free < needed {
            return Err(CoreError::download(format!(
                "磁盘空间不足：需要 {}，仅剩 {}",
                human_size(needed),
                human_size(free)
            )));
        }
        Ok(())
    }

    fn ordered_sources(&self, spec: &TaskSpec) -> Vec<String> {
        let registry = self.mirrors.read().clone();
        match registry {
            Some(r) => r.rank_urls(&spec.sources),
            None => spec.sources.clone(),
        }
    }

    fn record_source(&self, url: &str, success: bool, latency_ms: f64) {
        if let Some(registry) = self.mirrors.read().clone() {
            registry.record_url(url, success, latency_ms);
        }
    }

    async fn download_once(
        &self,
        spec: &TaskSpec,
        token: &CancellationToken,
        progress_cell: &Arc<Mutex<Progress>>,
    ) -> CoreResult<()> {
        let dest = &spec.dest;
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let part = part_path(dest);
        let meta_path = meta_path(dest);

        // 1) 多源探测，选健康源
        let sources = self.ordered_sources(spec);
        let mut info: Option<FileInfo> = None;
        let mut last_err = CoreError::download("没有可用的下载源");
        for url in &sources {
            let started = Instant::now();
            match probe(&self.client, url, token).await {
                Ok(i) => {
                    self.record_source(url, true, started.elapsed().as_millis() as f64);
                    info = Some(i);
                    break;
                }
                Err(e) if matches!(e, CoreError::Canceled) => return Err(e),
                Err(e) => {
                    self.record_source(url, false, 0.0);
                    warn!(url = %url, error = %e, "下载源探测失败");
                    last_err = e;
                }
            }
        }
        let info = info.ok_or(last_err)?;
        let total = spec.expected_size.or(info.size);

        // 2) 下载计划（优先续传）
        let plan = self.load_or_plan(&meta_path, &info, total).await?;

        // 3) 打开 / 预分配临时文件
        if plan.resumed {
            let f = tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&part)
                .await?;
            if let Some(t) = total {
                let len = f.metadata().await?.len();
                if len < t {
                    f.set_len(t).await?;
                }
            }
        } else {
            let f = tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&part)
                .await?;
            if let Some(t) = total {
                f.set_len(t).await?;
            }
        }

        // 4) 分段并行下载
        let whole_file = plan.segments.len() == 1;
        let counters: Vec<Arc<AtomicU64>> = plan
            .segments
            .iter()
            .map(|s| Arc::new(AtomicU64::new(s.done)))
            .collect();
        let mut handles = Vec::with_capacity(plan.segments.len());
        for (seg, counter) in plan.segments.iter().cloned().zip(counters.iter().cloned()) {
            let client = self.client.clone();
            let url = info.url.clone();
            let part = part.clone();
            let token = token.clone();
            handles.push(tokio::spawn(async move {
                download_segment(client, url, seg, counter, part, token.clone(), whole_file).await
            }));
        }

        // 5) 进度上报 + 元数据定期持久化
        let stop = Arc::new(AtomicBool::new(false));
        let ticker = tokio::spawn(progress_ticker(
            spec.id,
            total,
            progress_cell.clone(),
            self.event_tx.clone(),
            meta_path.clone(),
            plan.file.clone(),
            counters.clone(),
            stop.clone(),
        ));

        // 6) 等待全部分段
        let mut results = Vec::with_capacity(handles.len());
        for h in handles {
            match h.await {
                Ok(r) => results.push(r),
                Err(join_err) => results.push(Err(CoreError::download(format!(
                    "分段任务异常退出: {join_err}"
                )))),
            }
        }
        let cancelled = token.is_cancelled();
        stop.store(true, Ordering::Relaxed);
        let _ = ticker.await;
        if cancelled {
            // 暂停/取消：把最新进度写进元数据，便于续传
            let _ = write_meta(&meta_path, &plan.file.updated(&counters));
        }
        for r in results {
            r?;
        }
        Ok(())
    }

    async fn load_or_plan(
        &self,
        meta_path: &Path,
        info: &FileInfo,
        total: Option<u64>,
    ) -> CoreResult<Plan> {
        if let Ok(bytes) = tokio::fs::read(meta_path).await {
            if let Ok(saved) = serde_json::from_slice::<PlanFile>(&bytes) {
                let total_match = match (saved.total, total) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) => saved.url == info.url,
                    _ => false,
                };
                if total_match && saved.accepts_range == info.accepts_ranges {
                    let resumed = saved.segments.iter().any(|s| s.done > 0);
                    if resumed {
                        debug!(url = %info.url, "发现可续传的下载进度");
                    }
                    return Ok(Plan {
                        resumed,
                        segments: saved.segments.clone(),
                        file: saved,
                    });
                }
            }
            warn!("续传元数据不匹配，将重新下载");
        }
        let segments = match total {
            Some(t) => plan_segments(t, info.accepts_ranges, &self.cfg),
            None => vec![SegState {
                start: 0,
                end: None,
                done: 0,
            }],
        };
        let file = PlanFile {
            url: info.url.clone(),
            total,
            accepts_range: info.accepts_ranges,
            segments: segments.clone(),
        };
        Ok(Plan {
            resumed: false,
            segments,
            file,
        })
    }

    async fn verify_and_commit(&self, spec: &TaskSpec) -> CoreResult<u64> {
        let part = part_path(&spec.dest);
        let size = tokio::fs::metadata(&part).await?.len();
        if let Some(expected) = spec.expected_size {
            if size != expected {
                return Err(CoreError::download(format!(
                    "文件大小不符：期望 {expected} 字节，实际 {size} 字节"
                )));
            }
        }
        if size == 0 {
            return Err(CoreError::download("下载结果为空文件"));
        }
        if self.cfg.verify_hash {
            if let Some(expected) = spec.sha1.as_deref() {
                let actual = sha1_file(&part).await?;
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(CoreError::download(format!(
                        "文件校验失败：期望 sha1 {expected}，实际 {actual}"
                    )));
                }
            }
        }
        tokio::fs::rename(&part, &spec.dest).await?;
        let _ = tokio::fs::remove_file(meta_path(&spec.dest)).await;
        Ok(size)
    }

    fn cleanup_part_files(&self, spec: &TaskSpec) {
        let _ = std::fs::remove_file(part_path(&spec.dest));
        let _ = std::fs::remove_file(meta_path(&spec.dest));
    }
}

struct Plan {
    resumed: bool,
    segments: Vec<SegState>,
    file: PlanFile,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SegState {
    start: u64,
    /// 段末尾（含）；None 表示未知大小、读到流结束。
    end: Option<u64>,
    done: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PlanFile {
    url: String,
    total: Option<u64>,
    accepts_range: bool,
    segments: Vec<SegState>,
}

impl PlanFile {
    fn updated(&self, counters: &[Arc<AtomicU64>]) -> PlanFile {
        let mut p = self.clone();
        if p.segments.len() == counters.len() {
            for (s, c) in p.segments.iter_mut().zip(counters.iter()) {
                s.done = c.load(Ordering::Relaxed);
            }
        }
        p
    }
}

struct FileInfo {
    url: String,
    size: Option<u64>,
    accepts_ranges: bool,
}

/// 按大小与配置决定分段方案。
fn plan_segments(total: u64, accepts_range: bool, cfg: &EngineConfig) -> Vec<SegState> {
    if total == 0 {
        return Vec::new();
    }
    if !accepts_range || total <= cfg.segment_min_bytes * 2 {
        return vec![SegState {
            start: 0,
            end: Some(total - 1),
            done: 0,
        }];
    }
    let max_seg = cfg.max_segments.max(2) as u64;
    let target = (total / max_seg).max(cfg.segment_min_bytes);
    let n = ((total / target) as usize).clamp(2, cfg.max_segments.max(2));
    let chunk = total / n as u64;
    let mut segs = Vec::with_capacity(n);
    let mut start = 0u64;
    for i in 0..n {
        let end = if i == n - 1 {
            total - 1
        } else {
            start + chunk - 1
        };
        segs.push(SegState {
            start,
            end: Some(end),
            done: 0,
        });
        start = end + 1;
    }
    segs
}

/// 探测一个源：先 HEAD，拿不到信息再 Range 0-0。
async fn probe(client: &HttpClient, url: &str, token: &CancellationToken) -> CoreResult<FileInfo> {
    let head = tokio::select! {
        _ = token.cancelled() => return Err(CoreError::Canceled),
        r = client.raw().head(url).send() => r?,
    };
    if head.status().is_success() {
        // reqwest 对 HEAD 响应的 content_length() 来自 body size hint（恒为 0），
        // 必须直接读 Content-Length 头；否则多源探测会误判文件大小为 0，
        // 无 expected_size 的任务会“空完成”。
        let size = head
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let accepts = head
            .headers()
            .get(reqwest::header::ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.eq_ignore_ascii_case("bytes"))
            .unwrap_or(false);
        if size.is_some() || accepts {
            return Ok(FileInfo {
                url: url.into(),
                size,
                accepts_ranges: accepts,
            });
        }
    }
    let resp = tokio::select! {
        _ = token.cancelled() => return Err(CoreError::Canceled),
        r = client
            .raw()
            .get(url)
            .header(reqwest::header::RANGE, "bytes=0-0")
            .send() => r?,
    };
    let status = resp.status();
    if status == reqwest::StatusCode::PARTIAL_CONTENT {
        let total = parse_content_range_total(resp.headers());
        return Ok(FileInfo {
            url: url.into(),
            size: total,
            accepts_ranges: true,
        });
    }
    if status.is_success() {
        return Ok(FileInfo {
            url: url.into(),
            size: resp.content_length(),
            accepts_ranges: false,
        });
    }
    Err(CoreError::download(format!("源探测失败 HTTP {status}")))
}

/// 从 Content-Range 头解析总大小（"bytes 0-0/12345" → 12345）。
fn parse_content_range_total(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let v = headers.get(reqwest::header::CONTENT_RANGE)?.to_str().ok()?;
    v.rsplit('/').next()?.trim().parse::<u64>().ok()
}

/// 下载一个分段（支持从 done 偏移续传）。
async fn download_segment(
    client: Arc<HttpClient>,
    url: String,
    seg: SegState,
    counter: Arc<AtomicU64>,
    part: PathBuf,
    token: CancellationToken,
    whole_file: bool,
) -> CoreResult<()> {
    let seg_len = seg.end.map(|e| e + 1 - seg.start);
    if let Some(len) = seg_len {
        if seg.done >= len {
            return Ok(()); // 该段此前已完成（元数据滞后的边界情况）
        }
    }
    let mut done = seg.done;
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&part)
        .await?;

    let pos_before = seg.start + done;
    let range = match seg.end {
        Some(end) => format!("bytes={pos_before}-{end}"),
        None => format!("bytes={pos_before}-"),
    };
    let mut resp = tokio::select! {
        _ = token.cancelled() => return Err(CoreError::Canceled),
        r = client
            .raw()
            .get(&url)
            .header(reqwest::header::RANGE, range)
            .send() => r?,
    };

    let mut pos = pos_before;
    if resp.status() == reqwest::StatusCode::OK {
        // 服务器忽略 Range：只有整文件请求才能接收 200
        let can_restart = seg.start == 0 && whole_file;
        if !can_restart {
            return Err(CoreError::download("服务器不支持 Range 分段（返回 200）"));
        }
        if done > 0 {
            done = 0;
            counter.store(0, Ordering::Relaxed);
            file.set_len(0).await?;
        }
        pos = 0;
    } else if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        let status = resp.status();
        return Err(CoreError::download(format!("下载请求失败 HTTP {status}")));
    }

    file.seek(std::io::SeekFrom::Start(pos)).await?;
    while let Some(chunk) = tokio::select! {
        _ = token.cancelled() => return Err(CoreError::Canceled),
        c = resp.chunk() => c?,
    } {
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        counter.store(done, Ordering::Relaxed);
    }
    file.flush().await?;
    if let Some(len) = seg_len {
        if done < len {
            return Err(CoreError::download(format!(
                "连接提前结束：本段应得 {len} 字节，实得 {done} 字节"
            )));
        }
    }
    Ok(())
}

/// 进度上报与元数据持久化的后台循环。
#[allow(clippy::too_many_arguments)]
async fn progress_ticker(
    id: TaskId,
    total: Option<u64>,
    progress_cell: Arc<Mutex<Progress>>,
    event_tx: broadcast::Sender<DownloadEvent>,
    meta_path: PathBuf,
    mut plan_file: PlanFile,
    counters: Vec<Arc<AtomicU64>>,
    stop: Arc<AtomicBool>,
) {
    let mut interval = tokio::time::interval(Duration::from_millis(400));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut meter = SpeedMeter::new(0);
    let mut tick: u32 = 0;
    while !stop.load(Ordering::Relaxed) {
        interval.tick().await;
        tick += 1;
        let mut downloaded = 0u64;
        if counters.len() == plan_file.segments.len() {
            for (s, c) in plan_file.segments.iter_mut().zip(counters.iter()) {
                let d = c.load(Ordering::Relaxed);
                s.done = d;
                downloaded += d;
            }
        }
        let speed = meter.update(downloaded);
        {
            let mut p = progress_cell.lock();
            p.downloaded = downloaded;
            p.total = total;
            p.speed_bps = speed;
        }
        let _ = event_tx.send(DownloadEvent::Progress {
            id,
            progress: Progress {
                downloaded,
                total,
                speed_bps: speed,
            },
        });
        if tick.is_multiple_of(5) {
            let _ = write_meta(&meta_path, &plan_file);
        }
    }
}

/// 平滑速度估计（EWMA）。
struct SpeedMeter {
    last_bytes: u64,
    last: Instant,
    ema: f64,
}

impl SpeedMeter {
    fn new(initial: u64) -> Self {
        Self {
            last_bytes: initial,
            last: Instant::now(),
            ema: 0.0,
        }
    }

    fn update(&mut self, current: u64) -> f64 {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        if dt >= 0.25 {
            let rate = current.saturating_sub(self.last_bytes) as f64 / dt;
            self.ema = if self.ema <= 0.0 {
                rate
            } else {
                self.ema * 0.7 + rate * 0.3
            };
            self.last = now;
            self.last_bytes = current;
        }
        self.ema
    }
}

fn write_meta(meta_path: &Path, plan: &PlanFile) -> std::io::Result<()> {
    let json = serde_json::to_vec(plan)?;
    let tmp = meta_path.with_extension("json.tmp");
    std::fs::write(&tmp, &json)?;
    std::fs::rename(&tmp, meta_path)
}

/// 流式计算文件 SHA-1（不整读进内存）。
async fn sha1_file(path: &Path) -> CoreResult<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

fn meta_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part.meta.json");
    PathBuf::from(s)
}

fn remove_from_queue(queue: &mut BinaryHeap<QueueEntry>, id: TaskId) -> Option<QueueEntry> {
    let items: Vec<QueueEntry> = queue.drain().collect();
    let mut removed = None;
    for e in items {
        if e.spec.id == id && removed.is_none() {
            removed = Some(e);
        } else {
            queue.push(e);
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_segments_small_file_single() {
        let cfg = EngineConfig::default();
        let segs = plan_segments(1024, true, &cfg);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].end, Some(1023));
    }

    #[test]
    fn plan_segments_large_file_splits() {
        let cfg = EngineConfig {
            concurrent_tasks: 3,
            max_retries: 5,
            max_segments: 4,
            segment_min_bytes: 256 * 1024,
            verify_hash: true,
        };
        let total = 1024 * 1024u64;
        let segs = plan_segments(total, true, &cfg);
        assert_eq!(segs.len(), 4);
        // 段之间无缝衔接
        for w in segs.windows(2) {
            assert_eq!(w[1].start, w[0].end.unwrap() + 1);
        }
        assert_eq!(segs.last().unwrap().end, Some(total - 1));
    }

    #[test]
    fn plan_segments_no_range_support_single() {
        let cfg = EngineConfig::default();
        let segs = plan_segments(64 * 1024 * 1024, false, &cfg);
        assert_eq!(segs.len(), 1);
    }

    #[test]
    fn content_range_parse() {
        let mut map = reqwest::header::HeaderMap::new();
        map.insert(
            reqwest::header::CONTENT_RANGE,
            reqwest::header::HeaderValue::from_static("bytes 0-0/12345"),
        );
        assert_eq!(parse_content_range_total(&map), Some(12345));
    }
}
