// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 下载引擎集成测试：本地假 HTTP 服务器验证真实下载链路。

mod mock_http;

use std::sync::Arc;
use std::time::{Duration, Instant};

use sha1::{Digest, Sha1};
use tokio::sync::broadcast;
use zynova_download::{DownloadEngine, DownloadEvent, EngineConfig, Priority, TaskSpec};
use zynova_network::HttpClient;
use zynova_storage::Database;

use mock_http::{MockOptions, MockServer};

/// 确定性伪随机数据（不引入 rand 依赖）。
fn pseudo_data(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut v = Vec::with_capacity(len);
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.push((x & 0xFF) as u8);
    }
    v
}

fn sha1_hex(data: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(data);
    hex::encode(h.finalize())
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zynova-dl-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_cfg(concurrent: usize) -> EngineConfig {
    EngineConfig {
        concurrent_tasks: concurrent,
        max_retries: 2,
        max_segments: 4,
        segment_min_bytes: 256 * 1024,
        verify_hash: true,
    }
}

async fn make_engine(cfg: EngineConfig) -> Arc<DownloadEngine> {
    let client = Arc::new(HttpClient::new("zynova-download-test").unwrap());
    let db = Arc::new(Database::open_in_memory().unwrap());
    DownloadEngine::new(client, db, cfg)
}

async fn wait_event(
    rx: &mut broadcast::Receiver<DownloadEvent>,
    timeout: Duration,
    pred: impl Fn(&DownloadEvent) -> bool,
) -> DownloadEvent {
    let deadline = Instant::now() + timeout;
    loop {
        let remain = deadline.saturating_duration_since(Instant::now());
        if remain.is_zero() {
            panic!("等待事件超时");
        }
        match tokio::time::timeout(remain, rx.recv()).await {
            Ok(Ok(ev)) if pred(&ev) => return ev,
            Ok(Ok(_)) => continue,
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(e)) => panic!("事件通道错误: {e}"),
            Err(_) => panic!("等待事件超时"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_file_with_segments_and_verifies() {
    let data = pseudo_data(1024 * 1024, 42);
    let server = MockServer::start(
        data.clone(),
        MockOptions {
            supports_range: true,
            close_after_bytes: None,
            chunk_delay_ms: 0,
        },
    );
    let dir = tmp_dir("simple");
    let dest = dir.join("out.bin");
    let engine = make_engine(test_cfg(2)).await;
    let mut rx = engine.subscribe();
    let spec = TaskSpec::new("分段下载测试", server.url.clone(), dest.clone())
        .with_sha1(sha1_hex(&data))
        .with_size(data.len() as u64);
    engine.enqueue(spec);
    wait_event(&mut rx, Duration::from_secs(60), |e| {
        matches!(e, DownloadEvent::Completed { .. })
    })
    .await;
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    // 多段下载应产生 Range 请求
    assert!(
        server
            .range_requests
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
    );
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn resumes_from_partial_state() {
    let data = pseudo_data(512 * 1024, 7);
    let server = MockServer::start(
        data.clone(),
        MockOptions {
            supports_range: true,
            close_after_bytes: None,
            chunk_delay_ms: 0,
        },
    );
    let dir = tmp_dir("resume");
    let dest = dir.join("out.bin");
    // 预置一半进度 + 续传元数据（单段，已完成一半）
    let half = data.len() / 2;
    let part = dest.with_extension("bin.part");
    std::fs::write(&part, &data[..0]).unwrap();
    let meta = serde_json::json!({
        "url": server.url,
        "total": data.len(),
        "accepts_range": true,
        "segments": [
            {"start": 0, "end": data.len() as u64 - 1, "done": half}
        ]
    });
    let meta_path = dest.with_extension("bin.part.meta.json");
    std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();

    let engine = make_engine(test_cfg(1)).await;
    let mut rx = engine.subscribe();
    let spec = TaskSpec::new("续传测试", server.url.clone(), dest.clone())
        .with_sha1(sha1_hex(&data))
        .with_size(data.len() as u64);
    engine.enqueue(spec);
    wait_event(&mut rx, Duration::from_secs(60), |e| {
        matches!(e, DownloadEvent::Completed { .. })
    })
    .await;
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert!(
        server
            .range_requests
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
    );
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_on_hash_mismatch() {
    let data = pseudo_data(256 * 1024, 99);
    let server = MockServer::start(data, MockOptions::default());
    let dir = tmp_dir("mismatch");
    let dest = dir.join("out.bin");
    let engine = make_engine(EngineConfig {
        concurrent_tasks: 1,
        max_retries: 1,
        max_segments: 4,
        segment_min_bytes: 256 * 1024,
        verify_hash: true,
    })
    .await;
    let mut rx = engine.subscribe();
    let spec = TaskSpec::new("校验测试", server.url.clone(), dest.clone())
        .with_sha1("deadbeefdeadbeefdeadbeefdeadbeefdeadbeef");
    engine.enqueue(spec);
    let ev = wait_event(&mut rx, Duration::from_secs(60), |e| {
        matches!(e, DownloadEvent::Failed { .. })
    })
    .await;
    match ev {
        DownloadEvent::Failed { reason, .. } => assert!(reason.contains("校验失败")),
        other => panic!("意外的event: {other:?}"),
    }
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_and_cleans_part() {
    let data = pseudo_data(4 * 1024 * 1024, 123);
    let server = MockServer::start(
        data,
        MockOptions {
            supports_range: true,
            close_after_bytes: None,
            chunk_delay_ms: 60,
        },
    );
    let dir = tmp_dir("cancel");
    let dest = dir.join("out.bin");
    let engine = make_engine(test_cfg(1)).await;
    let mut rx = engine.subscribe();
    let id = engine.enqueue(TaskSpec::new("取消测试", server.url.clone(), dest.clone()));
    wait_event(&mut rx, Duration::from_secs(30), |e| {
        matches!(e, DownloadEvent::Started { .. })
    })
    .await;
    // 下载总耗时约 1 秒（4 段并行，每段 16 块 × 60ms），这里只等 150ms 再取消
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(engine.cancel(id));
    wait_event(&mut rx, Duration::from_secs(30), |e| {
        matches!(e, DownloadEvent::Canceled { .. })
    })
    .await;
    // 临时文件被清理
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!dest.with_extension("bin.part").exists());
    assert!(engine.list().iter().all(|t| t.id != id));
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_then_resume_completes() {
    let data = pseudo_data(2 * 1024 * 1024, 321);
    let server = MockServer::start(
        data.clone(),
        MockOptions {
            supports_range: true,
            close_after_bytes: None,
            chunk_delay_ms: 60,
        },
    );
    let dir = tmp_dir("pause");
    let dest = dir.join("out.bin");
    let engine = make_engine(test_cfg(1)).await;
    let mut rx = engine.subscribe();
    let id = engine.enqueue(TaskSpec::new("暂停测试", server.url.clone(), dest.clone()));
    wait_event(&mut rx, Duration::from_secs(30), |e| {
        matches!(e, DownloadEvent::Started { .. })
    })
    .await;
    // 下载总耗时约 480ms（4 段并行，每段 8 块 × 60ms），150ms 时仍在下载
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(engine.pause(id));
    wait_event(&mut rx, Duration::from_secs(30), |e| {
        matches!(e, DownloadEvent::Paused { .. })
    })
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(engine.resume(id));
    wait_event(&mut rx, Duration::from_secs(120), |e| {
        matches!(e, DownloadEvent::Completed { .. })
    })
    .await;
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn priority_order_respected() {
    let data = pseudo_data(2 * 1024 * 1024, 777);
    let server = MockServer::start(
        data,
        MockOptions {
            supports_range: true,
            close_after_bytes: None,
            chunk_delay_ms: 60,
        },
    );
    let dir = tmp_dir("priority");
    let engine = make_engine(test_cfg(1)).await; // 单并发：排队顺序决定启动顺序
    let mut rx = engine.subscribe();
    let slow_id = engine.enqueue(
        TaskSpec::new("慢任务", server.url.clone(), dir.join("a.bin"))
            .with_priority(Priority::Normal),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let low_id = engine.enqueue(
        TaskSpec::new("低优先级", server.url.clone(), dir.join("b.bin"))
            .with_priority(Priority::Low),
    );
    let crit_id = engine.enqueue(
        TaskSpec::new("紧急任务", server.url.clone(), dir.join("c.bin"))
            .with_priority(Priority::Critical),
    );
    let mut started_order: Vec<uuid::Uuid> = Vec::new();
    for _ in 0..3 {
        let ev = wait_event(&mut rx, Duration::from_secs(60), |e| {
            matches!(e, DownloadEvent::Started { .. })
        })
        .await;
        if let DownloadEvent::Started { id } = ev {
            started_order.push(id);
        }
    }
    assert_eq!(started_order[0], slow_id);
    // 紧急任务先于低优先级启动
    assert_eq!(started_order[1], crit_id);
    assert_eq!(started_order[2], low_id);
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_task_restored_from_history() {
    let db = Arc::new(Database::open_in_memory().unwrap());
    let id = uuid::Uuid::new_v4();
    db.record_download_started(
        &id.to_string(),
        "暂停任务",
        "http://127.0.0.1:9/none",
        "/tmp/none.bin",
        None,
        None,
        1,
    )
    .unwrap();
    db.set_download_status(&id.to_string(), "paused", None, None, 2)
        .unwrap();
    let client = Arc::new(HttpClient::new("zynova-download-test").unwrap());
    let engine = DownloadEngine::new(client, db, test_cfg(1));
    let list = engine.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, id);
    assert_eq!(list[0].state, zynova_download::TaskState::Paused);
}
