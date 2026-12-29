// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-network：网络层。
//!
//! - [`HttpClient`]：统一 HTTP 客户端（超时、UA、连接池、TLS）。
//! - [`HostHealth`]：按主机记录成败与延迟，指导多源下载排序。
//! - [`MirrorRegistry`]：已知镜像源登记与 URL 健康度排序。
//! - [`RetryPolicy`]：指数退避 + 抖动的重试策略。
//! - [`RateLimiter`]：令牌桶限速，保护公共 API。

pub mod client;
pub mod health;
pub mod mirror;
pub mod rate_limit;
pub mod retry;

pub use client::HttpClient;
pub use health::HostHealth;
pub use mirror::{Mirror, MirrorRegistry, ResourceKind};
pub use rate_limit::RateLimiter;
pub use retry::RetryPolicy;
