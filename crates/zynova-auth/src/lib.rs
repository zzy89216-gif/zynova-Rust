// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-auth：账号认证模块。
//!
//! 支持三类账号登录：
//! - 离线账号（[`offline`]）：UUID 按 Minecraft 离线规则（`MD5("OfflinePlayer:<名字>")`）计算；
//! - 微软账号（[`microsoft`]）：OAuth 设备码流 → Xbox Live → XSTS → Minecraft 服务完整链路；
//! - 第三方外置账号（[`authlib`]）：authlib-injector 兼容验证服务器（LittleSkin 等）。
//!
//! 安全约定（模块内强制）：
//! - 所有令牌只存放在 [`SecretsStore`](zynova_config::SecretsStore)（0600 权限文件），
//!   绝不写入数据库 `extra` 字段或任何日志；
//! - 含令牌的类型 `Debug` 输出自动脱敏（`[已隐藏]`）；
//! - 错误信息只包含 HTTP 状态码与服务器给定的用户可读消息，绝不回显令牌或密码。
//!
//! 典型用法：
//! - 微软登录：[`MicrosoftAuth::fetch_device_code`] 展示设备码 →
//!   [`MicrosoftAuth::login_full`] 完成整链 → [`AccountManager::add_microsoft`] 落库；
//! - 外置登录：[`authlib::fetch_server_meta`] 展示服务器 →
//!   [`AuthlibClient::authenticate`] → [`AccountManager::add_authlib`] 落库；
//! - 启动游戏：[`AccountManager::prepare_launch`] / [`AccountManager::launch_profile`]
//!   得到 [`LaunchProfile`]（authlib 账号再配合 [`AuthlibInjectArgs`] 生成注入参数）。

pub mod authlib;
pub mod error_codes;
pub mod manager;
pub mod microsoft;
pub mod offline;

pub use authlib::{AuthResult, AuthlibClient, AuthlibInjectArgs, ServerMeta, YggProfile};
pub use manager::{
    account_log_summary, authlib_access_key, ms_access_key, ms_refresh_key, normalize_uuid_dashed,
    uuid_undashed, AccountExtra, AccountManager, LaunchProfile, TokenRefresh, UserType,
    KIND_AUTHLIB, KIND_MICROSOFT, KIND_OFFLINE,
};
pub use microsoft::{
    DeviceCodeResponse, McCape, McProfile, McSkin, McToken, MicrosoftAuth, MicrosoftLogin,
    MicrosoftTokenRefresher, TokenPoll, TokenResponse, XboxAuth,
};
pub use offline::{offline_game_uuid, offline_profile, Profile};

/// 认证模块默认 HTTP User-Agent。
pub const AUTH_USER_AGENT: &str = "zynova-auth";

/// 构建认证模块默认共享的 HTTP 客户端。
///
/// 复用 [`zynova_network::HttpClient`] 的超时、UA 与连接池配置；
/// 也可以由调用方传入自己的 `reqwest::Client`（例如全局共享客户端）。
pub fn default_http_client() -> zynova_core::CoreResult<reqwest::Client> {
    let client = zynova_network::HttpClient::new(AUTH_USER_AGENT)?;
    Ok(client.raw().clone())
}

/// （内部宏）为包含敏感字段的类型生成脱敏 `Debug` 实现：
/// `hide` 列表中的字段一律显示为 `[已隐藏]`，防止令牌被打印到日志。
macro_rules! impl_redacted_debug {
    ($ty:ident { show: [$($show:ident),* $(,)?], hide: [$($hide:ident),* $(,)?] $(,)? }) => {
        impl std::fmt::Debug for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($ty))
                    $(.field(stringify!($show), &self.$show))*
                    $(.field(stringify!($hide), &"[已隐藏]"))*
                    .finish()
            }
        }
    };
}
pub(crate) use impl_redacted_debug;
