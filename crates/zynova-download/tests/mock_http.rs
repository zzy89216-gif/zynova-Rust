// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 测试用最小 HTTP 服务器：支持 Range / 慢速 / 中途断开模拟。
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct MockOptions {
    /// 是否接受 Range（模拟支持/不支持断点续传的服务器）。
    pub supports_range: bool,
    /// 发送这么多字节后直接断开连接（模拟传输中断）。
    pub close_after_bytes: Option<usize>,
    /// 每块数据之间的延迟毫秒（模拟慢速网络）。
    pub chunk_delay_ms: u64,
}

pub struct MockServer {
    pub url: String,
    pub data: Arc<Vec<u8>>,
    pub requests: Arc<AtomicUsize>,
    pub range_requests: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
}

impl MockServer {
    pub fn start(data: Vec<u8>, opts: MockOptions) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定端口失败");
        let addr = listener.local_addr().unwrap();
        let data = Arc::new(data);
        let requests = Arc::new(AtomicUsize::new(0));
        let range_requests = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        listener.set_nonblocking(true).expect("设置非阻塞失败");
        let shutdown_thread = shutdown.clone();
        let t_data = data.clone();
        let t_requests = requests.clone();
        let t_range_requests = range_requests.clone();
        let t_shutdown = shutdown_thread.clone();
        std::thread::spawn(move || {
            let data = t_data;
            let requests = t_requests;
            let range_requests = t_range_requests;
            let shutdown_thread = t_shutdown;
            while !shutdown_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let data = data.clone();
                        let requests = requests.clone();
                        let range_requests = range_requests.clone();
                        let shutdown = shutdown_thread.clone();
                        let opts = opts.clone();
                        std::thread::spawn(move || {
                            handle_conn(stream, data, requests, range_requests, &opts, shutdown);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        Self {
            url: format!("http://{addr}/file"),
            data,
            requests,
            range_requests,
            shutdown,
        }
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

fn handle_conn(
    stream: TcpStream,
    data: Arc<Vec<u8>>,
    requests: Arc<AtomicUsize>,
    range_requests: Arc<AtomicUsize>,
    opts: &MockOptions,
    shutdown: Arc<AtomicBool>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let method = request_line
        .split_whitespace()
        .next()
        .unwrap_or("GET")
        .to_string();
    let mut range: Option<(u64, Option<u64>)> = None;
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                if line.trim().is_empty() {
                    break;
                }
            }
            Err(_) => return,
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("range:") {
            range_requests.fetch_add(1, Ordering::Relaxed);
            range = parse_range(lower.trim_start_matches("range:").trim());
        }
    }
    requests.fetch_add(1, Ordering::Relaxed);
    let mut stream = stream;

    if method == "HEAD" {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: {}\r\nConnection: close\r\n\r\n",
            data.len(),
            if opts.supports_range { "bytes" } else { "none" }
        );
        let _ = stream.write_all(head.as_bytes());
        return;
    }

    let last = data.len() as u64 - 1;
    let (req_start, req_end) = match range {
        Some((s, e)) => (s, e),
        None => (0, None),
    };
    if req_start >= data.len() as u64 {
        let _ = stream.write_all(
            b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let satisfies = opts.supports_range && range.is_some();
    let (start, end) = if satisfies {
        (
            req_start.min(last),
            req_end.map(|e| e.min(last)).unwrap_or(last),
        )
    } else {
        (0, last)
    };
    let status = if satisfies { 206 } else { 200 };
    let slice = &data[start as usize..=(end as usize)];
    let mut head = format!(
        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\n",
        slice.len()
    );
    if satisfies {
        head.push_str(&format!(
            "Content-Range: bytes {start}-{end}/{}\r\n",
            data.len()
        ));
    }
    if opts.supports_range {
        head.push_str("Accept-Ranges: bytes\r\n");
    }
    head.push_str("Connection: close\r\n\r\n");
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let mut sent = 0usize;
    for chunk in slice.chunks(64 * 1024) {
        if shutdown.load(Ordering::Relaxed) {
            return;
        }
        if stream.write_all(chunk).is_err() {
            return;
        }
        sent += chunk.len();
        if opts.chunk_delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(opts.chunk_delay_ms));
        }
        if let Some(limit) = opts.close_after_bytes {
            if sent >= limit {
                return; // 模拟中途断开
            }
        }
    }
}

fn parse_range(v: &str) -> Option<(u64, Option<u64>)> {
    let spec = v.strip_prefix("bytes=")?.trim();
    let (a, b) = spec.split_once('-')?;
    let start = a.trim().parse::<u64>().ok()?;
    let end = b.trim().parse::<u64>().ok();
    Some((start, end))
}
