// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 统一 HTTP 客户端。

use std::time::Duration;

use zynova_core::CoreResult;

/// 应用级共享 HTTP 客户端。复用连接池，避免每个请求新建连接。
///
/// 注意：不设置"整个请求"总超时（大文件下载会被误杀），
/// 只限制连接建立与单次读取间隔。
#[derive(Clone)]
pub struct HttpClient {
    inner: reqwest::Client,
}

impl HttpClient {
    /// 创建客户端；`user_agent` 标识应用，服务器据此识别。
    pub fn new(user_agent: &str) -> CoreResult<Self> {
        let inner = reqwest::Client::builder()
            .user_agent(user_agent)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .build()?;
        Ok(Self { inner })
    }

    /// 拿到底层 reqwest 客户端自由发请求。
    pub fn raw(&self) -> &reqwest::Client {
        &self.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn client_builds() {
        let c = HttpClient::new("zynova-rust-test").unwrap();
        assert!(c.raw().get("http://127.0.0.1:1/").send().await.is_err());
    }
}
