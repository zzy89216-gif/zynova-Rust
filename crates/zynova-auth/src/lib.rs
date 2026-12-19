//! zynova-auth：账号认证模块。
//!
//! 支持三类账号：
//! - **离线账号**：按 Minecraft 规则由玩家名派生 UUID（见 [`offline`]）；
//! - **Microsoft 账号**：OAuth 设备码流程，经 Xbox Live / XSTS 换取
//!   Minecraft 令牌（见 [`microsoft`]）；
//! - **authlib-injector 外置登录**：对接自建 / 第三方认证服务器（见 [`authlib`]）。
//!
//! 存储约定：
//! - 数据库（[`zynova_storage::Database`]）只存非敏感字段：用户名、玩家 UUID、
//!   认证服务器地址、皮肤 URL、令牌过期毫秒时间戳（`AccountRow.extra` JSON）；
//! - 所有令牌存于 [`zynova_config::SecretsStore`]，绝不写入数据库、日志或错误信息。
//!
//! 错误统一使用 [`zynova_core::CoreError::Auth`]（经 `CoreError::auth` 构造）。
//! 错误码到人话的映射见 [`error_codes`]。

pub mod authlib;
pub mod error_codes;
pub mod manager;
pub mod microsoft;
pub mod offline;

pub use authlib::{AuthlibMetaData, AuthlibProfile, AuthlibServerMeta, AuthlibSession};
pub use error_codes::{describe, describe_authlib_error, describe_oauth_error};
pub use manager::{AccountInfo, AccountManager, LaunchProfile};
pub use microsoft::{
    DeviceCodeResponse, McAuthResponse, McCape, McProfile, McSkin, MicrosoftAuth, MicrosoftSession,
    TokenResponse, XblUserToken, XstsToken,
};
pub use offline::{create_profile, offline_uuid, Profile};
