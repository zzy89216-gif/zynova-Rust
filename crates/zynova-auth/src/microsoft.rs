// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! Microsoft 账号登录：OAuth 设备码流 → Xbox Live → XSTS → Minecraft 服务。
//!
//! 登录链路（各步骤均可单独调用）：
//! 1. [`MicrosoftAuth::fetch_device_code`]：获取设备码与验证网址，展示给用户；
//! 2. [`MicrosoftAuth::poll_token`] / [`MicrosoftAuth::login_full`]：轮询令牌接口直到用户完成授权；
//! 3. [`MicrosoftAuth::xbl_authenticate`]：用微软访问令牌换取 Xbox Live 令牌（XBL）；
//! 4. [`MicrosoftAuth::xsts_authorize`]：用 XBL 令牌换取 XSTS 令牌（XErr → 中文错误）；
//! 5. [`MicrosoftAuth::minecraft_login`]：用 `XBL3.0 x=<uhs>;<xsts>` 换取 Minecraft 访问令牌；
//! 6. [`MicrosoftAuth::fetch_profile`]：拉取玩家档案（未购买 Minecraft 时 404 → 明确错误）。
//!
//! 令牌续期：[`MicrosoftAuth::refresh_oauth_token`]（refresh_token 换新令牌）+
//! [`MicrosoftAuth::refresh_full`]（完整续期链路）。
//!
//! 安全约束：所有令牌只经返回值与脱敏 `Debug` 暴露；任何请求失败信息
//! 只含状态码与服务器给定的用户可读消息，绝不包含令牌。

use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use zynova_config::SecretsStore;
use zynova_core::util::now_millis;
use zynova_core::{CoreError, CoreResult};
use zynova_storage::AccountRow;

use crate::error_codes;
use crate::impl_redacted_debug;
use crate::manager::{ms_access_key, ms_refresh_key, AccountExtra, TokenRefresh, KIND_MICROSOFT};

/// OAuth 设备码获取端点。
pub const DEVICE_CODE_URL: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
/// OAuth 令牌端点（设备码轮询与刷新共用）。
pub const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
/// Xbox Live 用户认证端点。
pub const XBL_AUTH_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
/// XSTS 授权端点。
pub const XSTS_AUTH_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
/// Minecraft 服务登录端点。
pub const MC_LOGIN_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
/// Minecraft 玩家档案端点。
pub const MC_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
/// OAuth 请求的 scope：Xbox Live 登录 + 离线刷新令牌。
pub const OAUTH_SCOPE: &str = "XboxLive.signin offline_access";
/// 设备码流的 OAuth grant type。
const GRANT_DEVICE_CODE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// 令牌接口的租户参数（个人微软账号）。
const TOKEN_TENANT: &str = "consumers";
/// XBL 认证的 RelyingParty。
const XBL_RELYING_PARTY: &str = "http://auth.xboxlive.com";
/// XSTS 授权的 RelyingParty（Minecraft 服务）。
const XSTS_RELYING_PARTY: &str = "rp://api.minecraftservices.com/";
/// XSTS SandboxId。
const XSTS_SANDBOX_ID: &str = "RETAIL";
/// 轮询期间允许的最大连续网络失败次数（超过则认为网络不可用，提前放弃）。
const MAX_POLL_FAILURES: u32 = 5;
/// 令牌刷新提前量：过期前 5 分钟即视为需要刷新。
pub const REFRESH_MARGIN_MILLIS: i64 = 5 * 60 * 1000;

// ---------- 数据模型 ----------

/// 设备码响应：包含用户需要在浏览器中输入的代码与验证网址。
#[derive(Clone, Deserialize)]
pub struct DeviceCodeResponse {
    /// 设备码（敏感：配合它可轮询出令牌，`Debug` 输出已脱敏）。
    #[serde(rename = "device_code")]
    pub device_code: String,
    /// 用户码：展示给用户，在验证页面输入。
    #[serde(rename = "user_code")]
    pub user_code: String,
    /// 验证网址：引导用户打开。
    #[serde(rename = "verification_uri")]
    pub verification_uri: String,
    /// 设备码有效期（秒）。
    #[serde(default)]
    pub expires_in: u64,
    /// 建议的轮询间隔（秒）。
    #[serde(default)]
    pub interval: u64,
    /// 服务端附带的提示消息（可直接展示给用户）。
    #[serde(default)]
    pub message: Option<String>,
}

impl_redacted_debug!(DeviceCodeResponse {
    show: [user_code, verification_uri, expires_in, interval, message],
    hide: [device_code],
});

/// OAuth 令牌响应（设备码流 / 刷新流共用）。
#[derive(Clone, Deserialize)]
pub struct TokenResponse {
    /// 微软 OAuth 访问令牌（用于 Xbox Live 认证；敏感）。
    #[serde(rename = "access_token")]
    pub access_token: String,
    /// 刷新令牌（用于续期；敏感）。刷新响应可能不携带，缺省为空串。
    #[serde(default)]
    pub refresh_token: String,
    /// 访问令牌有效期（秒）。
    #[serde(default)]
    pub expires_in: u64,
}

impl_redacted_debug!(TokenResponse {
    show: [expires_in],
    hide: [access_token, refresh_token],
});

/// Xbox Live / XSTS 响应中的 `DisplayClaims`。
#[derive(Clone, Debug, Deserialize)]
pub struct DisplayClaims {
    /// `xui` 声明数组（取第一个的 uhs）。
    #[serde(rename = "xui", default)]
    pub xui: Vec<XuiClaim>,
}

/// `xui` 声明：包含用户哈希（uhs）。
#[derive(Clone, Debug, Deserialize)]
pub struct XuiClaim {
    /// 用户哈希（User Hash）。
    #[serde(default)]
    pub uhs: String,
}

/// Xbox Live / XSTS 原始响应模型。
#[derive(Clone, Deserialize)]
pub struct XboxTokenResponse {
    /// 服务令牌（敏感）。
    #[serde(rename = "Token")]
    pub token: String,
    /// 显示声明（含 uhs）。
    #[serde(rename = "DisplayClaims", default)]
    pub display_claims: Option<DisplayClaims>,
}

impl_redacted_debug!(XboxTokenResponse {
    show: [display_claims],
    hide: [token],
});

/// XBL / XSTS 认证结果（两者响应结构一致）。
#[derive(Clone)]
pub struct XboxAuth {
    /// 服务令牌（敏感）。
    pub token: String,
    /// 用户哈希（uhs），与 XSTS 令牌一起构成 `XBL3.0` 身份令牌。
    pub uhs: String,
}

impl_redacted_debug!(XboxAuth {
    show: [uhs],
    hide: [token],
});

/// Minecraft 服务访问令牌。
#[derive(Clone, Deserialize)]
pub struct McToken {
    /// Minecraft 访问令牌（启动游戏用；敏感）。
    #[serde(rename = "access_token")]
    pub access_token: String,
    /// 有效期（秒）。
    #[serde(rename = "expires_in", default)]
    pub expires_in: u64,
}

impl_redacted_debug!(McToken {
    show: [expires_in],
    hide: [access_token],
});

/// Minecraft 玩家档案。
#[derive(Clone, Debug, Deserialize)]
pub struct McProfile {
    /// 档案 UUID（API 返回无连字符形式）。
    pub id: String,
    /// 玩家名。
    pub name: String,
    /// 皮肤列表。
    #[serde(default)]
    pub skins: Vec<McSkin>,
    /// 披风列表。
    #[serde(default)]
    pub capes: Vec<McCape>,
}

impl McProfile {
    /// 当前正在使用的皮肤（`state == "ACTIVE"`）。
    pub fn active_skin(&self) -> Option<&McSkin> {
        self.skins.iter().find(|skin| skin.state == "ACTIVE")
    }

    /// 当前正在使用的披风（`state == "ACTIVE"`）。
    pub fn active_cape(&self) -> Option<&McCape> {
        self.capes.iter().find(|cape| cape.state == "ACTIVE")
    }
}

/// 玩家皮肤条目。
#[derive(Clone, Debug, Deserialize)]
pub struct McSkin {
    /// 皮肤 ID。
    #[serde(default)]
    pub id: String,
    /// 状态（`ACTIVE` / 其他）。
    #[serde(default)]
    pub state: String,
    /// 皮肤贴图地址。
    pub url: String,
    /// 皮肤模型（`CLASSIC` / `SLIM`）。
    #[serde(default)]
    pub variant: Option<String>,
}

/// 玩家披风条目。
#[derive(Clone, Debug, Deserialize)]
pub struct McCape {
    /// 披风 ID。
    #[serde(default)]
    pub id: String,
    /// 状态（`ACTIVE` / 其他）。
    #[serde(default)]
    pub state: String,
    /// 披风贴图地址。
    pub url: String,
    /// 披风别名。
    #[serde(default)]
    pub alias: Option<String>,
}

/// 一次完整微软登录 / 续期的产出：Minecraft 档案 + 各级令牌。
#[derive(Clone)]
pub struct MicrosoftLogin {
    /// 玩家档案。
    pub profile: McProfile,
    /// Minecraft 访问令牌（敏感）。
    pub mc_token: McToken,
    /// 微软 OAuth 刷新令牌（敏感，用于下次续期）。
    pub refresh_token: String,
    /// Xbox 用户哈希（uhs / xuid）。
    pub uhs: String,
}

impl_redacted_debug!(MicrosoftLogin {
    show: [profile, mc_token, uhs],
    hide: [refresh_token],
});

/// 设备码令牌轮询的单次结果。
#[derive(Debug)]
pub enum TokenPoll {
    /// 用户尚未完成授权，继续等待。
    Pending,
    /// 服务端要求放慢轮询。
    SlowDown,
    /// 登录成功。
    Success(TokenResponse),
    /// 确定性失败（设备码过期、用户拒绝、client_id 错误等），应停止轮询。
    Failed(CoreError),
    /// 临时性错误（网络波动、5xx），可继续重试。
    Retry(CoreError),
}

// ---------- 请求体模型（私有） ----------

#[derive(Serialize)]
struct XblRequest<'a> {
    #[serde(rename = "Properties")]
    properties: XblProperties<'a>,
    #[serde(rename = "RelyingParty")]
    relying_party: &'a str,
    #[serde(rename = "TokenType")]
    token_type: &'a str,
}

#[derive(Serialize)]
struct XblProperties<'a> {
    #[serde(rename = "AuthMethod")]
    auth_method: &'a str,
    #[serde(rename = "SiteName")]
    site_name: &'a str,
    #[serde(rename = "RpsTicket")]
    rps_ticket: &'a str,
}

#[derive(Serialize)]
struct XstsRequest<'a> {
    #[serde(rename = "Properties")]
    properties: XstsProperties<'a>,
    #[serde(rename = "RelyingParty")]
    relying_party: &'a str,
    #[serde(rename = "TokenType")]
    token_type: &'a str,
}

#[derive(Serialize)]
struct XstsProperties<'a> {
    #[serde(rename = "SandboxId")]
    sandbox_id: &'a str,
    #[serde(rename = "UserTokens")]
    user_tokens: [&'a str; 1],
}

#[derive(Serialize)]
struct IdentityTokenRequest {
    #[serde(rename = "identityToken")]
    identity_token: String,
}

fn xbl_request<'a>(rps_ticket: &'a str) -> XblRequest<'a> {
    XblRequest {
        properties: XblProperties {
            auth_method: "RPS",
            site_name: "user.auth.xboxlive.com",
            rps_ticket,
        },
        relying_party: XBL_RELYING_PARTY,
        token_type: "JWT",
    }
}

fn xsts_request<'a>(xbl_token: &'a str) -> XstsRequest<'a> {
    XstsRequest {
        properties: XstsProperties {
            sandbox_id: XSTS_SANDBOX_ID,
            user_tokens: [xbl_token],
        },
        relying_party: XSTS_RELYING_PARTY,
        token_type: "JWT",
    }
}

// ---------- 认证客户端 ----------

/// Microsoft 认证客户端。
///
/// `client_id` 由调用方传入（配置里用户自填或项目常量）；
/// HTTP 客户端建议传全局共享的 [`reqwest::Client`]（可用
/// [`crate::default_http_client`] 构建）。
#[derive(Clone, Debug)]
pub struct MicrosoftAuth {
    http: reqwest::Client,
    client_id: String,
}

impl MicrosoftAuth {
    /// 创建认证客户端。
    pub fn new(http: reqwest::Client, client_id: impl Into<String>) -> Self {
        Self {
            http,
            client_id: client_id.into(),
        }
    }

    /// 当前使用的 client_id。
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// 步骤 1：获取设备码。把 `user_code` 与 `verification_uri` 展示给用户。
    pub async fn fetch_device_code(&self) -> CoreResult<DeviceCodeResponse> {
        let (status, body) = self
            .post_form(
                DEVICE_CODE_URL,
                &[
                    ("client_id", self.client_id.as_str()),
                    ("scope", OAUTH_SCOPE),
                ],
            )
            .await?;
        parse_device_code(status, &body)
    }

    /// 步骤 2：轮询令牌接口，直到用户完成授权或设备码过期。
    ///
    /// 处理 `authorization_pending` / `slow_down`；连续网络失败超过
    /// 上限后提前放弃。
    pub async fn poll_token(&self, device: &DeviceCodeResponse) -> CoreResult<TokenResponse> {
        let mut interval = Duration::from_secs(device.interval.max(1));
        let deadline = Instant::now() + Duration::from_secs(device.expires_in.max(1));
        let mut consecutive_failures: u32 = 0;
        loop {
            match self.request_token_poll(device).await {
                TokenPoll::Success(token) => return Ok(token),
                TokenPoll::Pending => consecutive_failures = 0,
                TokenPoll::SlowDown => {
                    consecutive_failures = 0;
                    interval += Duration::from_secs(1);
                }
                TokenPoll::Failed(err) => return Err(err),
                TokenPoll::Retry(err) => {
                    consecutive_failures += 1;
                    if consecutive_failures >= MAX_POLL_FAILURES {
                        return Err(err);
                    }
                    tracing::warn!(
                        "令牌轮询暂时失败，继续重试（{consecutive_failures}/{MAX_POLL_FAILURES}）"
                    );
                }
            }
            if Instant::now() >= deadline {
                return Err(CoreError::auth(
                    "等待授权超时：设备码已过期，请重新发起登录。",
                ));
            }
            tokio::time::sleep(interval).await;
        }
    }

    /// 令牌续期第一步：用刷新令牌换取新的 OAuth 令牌。
    ///
    /// 刷新被拒（`invalid_grant`）时返回「请重新登录」类错误。
    pub async fn refresh_oauth_token(&self, refresh_token: &str) -> CoreResult<TokenResponse> {
        let (status, body) = self
            .post_form(
                TOKEN_URL,
                &[
                    ("client_id", self.client_id.as_str()),
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh_token),
                    ("scope", OAUTH_SCOPE),
                ],
            )
            .await?;
        parse_refresh_response(status, &body, refresh_token)
    }

    /// 步骤 3：XBL 用户认证。
    ///
    /// 参考 Minecraft Wiki：XBL 拒绝带 `d=` 前缀的 RpsTicket（HTTP 400）时，
    /// 自动去掉前缀重试一次。
    pub async fn xbl_authenticate(&self, ms_access_token: &str) -> CoreResult<XboxAuth> {
        let first = self
            .post_json(XBL_AUTH_URL, &xbl_request(&format!("d={ms_access_token}")))
            .await?;
        let result = if first.0 == 400 {
            self.post_json(XBL_AUTH_URL, &xbl_request(ms_access_token))
                .await?
        } else {
            first
        };
        parse_xbl(result.0, &result.1)
    }

    /// 步骤 4：XSTS 授权。账号类问题（XErr）会转换为中文用户可读错误。
    pub async fn xsts_authorize(&self, xbl_token: &str, xbl_uhs: &str) -> CoreResult<XboxAuth> {
        let (status, body) = self
            .post_json(XSTS_AUTH_URL, &xsts_request(xbl_token))
            .await?;
        parse_xsts(status, &body, xbl_uhs)
    }

    /// 步骤 5：Minecraft 服务登录，换取 Minecraft 访问令牌。
    pub async fn minecraft_login(&self, uhs: &str, xsts_token: &str) -> CoreResult<McToken> {
        let body = IdentityTokenRequest {
            identity_token: format!("XBL3.0 x={uhs};{xsts_token}"),
        };
        let (status, text) = self.post_json(MC_LOGIN_URL, &body).await?;
        parse_mc_login(status, &text)
    }

    /// 步骤 6：拉取 Minecraft 玩家档案。
    ///
    /// 该账号未购买 Minecraft 时服务端返回 404，此处转为明确错误。
    pub async fn fetch_profile(&self, mc_access_token: &str) -> CoreResult<McProfile> {
        let resp = self
            .http
            .get(MC_PROFILE_URL)
            .bearer_auth(mc_access_token)
            .send()
            .await?;
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        parse_profile(status, &body)
    }

    /// 完整登录：设备码 → 轮询 → XBL → XSTS → Minecraft → 档案。
    pub async fn login_full(&self, device: &DeviceCodeResponse) -> CoreResult<MicrosoftLogin> {
        let token = self.poll_token(device).await?;
        self.chain_from_ms_token(&token.access_token, &token.refresh_token)
            .await
    }

    /// 完整续期：刷新令牌 → 新 OAuth 令牌 → XBL → XSTS → Minecraft → 档案。
    ///
    /// 刷新响应未携带新的 refresh_token 时沿用旧值。
    pub async fn refresh_full(&self, refresh_token: &str) -> CoreResult<MicrosoftLogin> {
        let token = self.refresh_oauth_token(refresh_token).await?;
        self.chain_from_ms_token(&token.access_token, &token.refresh_token)
            .await
    }

    async fn chain_from_ms_token(
        &self,
        ms_access_token: &str,
        refresh_token: &str,
    ) -> CoreResult<MicrosoftLogin> {
        let xbl = self.xbl_authenticate(ms_access_token).await?;
        let xsts = self.xsts_authorize(&xbl.token, &xbl.uhs).await?;
        let mc_token = self.minecraft_login(&xsts.uhs, &xsts.token).await?;
        let profile = self.fetch_profile(&mc_token.access_token).await?;
        Ok(MicrosoftLogin {
            profile,
            mc_token,
            refresh_token: refresh_token.to_string(),
            uhs: xsts.uhs,
        })
    }

    async fn post_form(&self, url: &str, form: &[(&str, &str)]) -> CoreResult<(u16, String)> {
        let resp = self.http.post(url).form(form).send().await?;
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        Ok((status, body))
    }

    async fn post_json<T: Serialize>(&self, url: &str, body: &T) -> CoreResult<(u16, String)> {
        let resp = self.http.post(url).json(body).send().await?;
        let status = resp.status().as_u16();
        let text = resp.text().await?;
        Ok((status, text))
    }

    async fn request_token_poll(&self, device: &DeviceCodeResponse) -> TokenPoll {
        match self
            .post_form(
                TOKEN_URL,
                &[
                    ("grant_type", GRANT_DEVICE_CODE),
                    ("device_code", device.device_code.as_str()),
                    ("client_id", self.client_id.as_str()),
                    ("tenant", TOKEN_TENANT),
                ],
            )
            .await
        {
            Ok((status, body)) => parse_token_poll(status, &body),
            Err(err) => TokenPoll::Retry(err),
        }
    }
}

// ---------- 响应解析（纯函数，便于单元测试） ----------

/// 解析设备码响应。
pub fn parse_device_code(status: u16, body: &str) -> CoreResult<DeviceCodeResponse> {
    if !(200..300).contains(&status) {
        let code = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string));
        let detail = match code.as_deref() {
            Some(c) => error_codes::microsoft_oauth_message(c).to_string(),
            None => format!("HTTP {status}"),
        };
        return Err(CoreError::auth(format!("获取设备码失败（{detail}）")));
    }
    let model: DeviceCodeResponse = serde_json::from_str(body)
        .map_err(|e| CoreError::auth(format!("设备码响应解析失败：{e}")))?;
    if model.device_code.is_empty() || model.user_code.is_empty() {
        return Err(CoreError::auth("设备码响应缺少 device_code 或 user_code"));
    }
    Ok(model)
}

/// 解析令牌接口的单次轮询结果。
pub fn parse_token_poll(status: u16, body: &str) -> TokenPoll {
    let value = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => v,
        Err(_) => {
            // 响应体不是 JSON：5xx 视为临时错误，其余视为失败
            return if (500..600).contains(&status) {
                TokenPoll::Retry(CoreError::network(format!(
                    "令牌接口服务端错误（HTTP {status}）"
                )))
            } else {
                TokenPoll::Failed(CoreError::auth(format!(
                    "令牌接口返回了无法解析的响应（HTTP {status}）"
                )))
            };
        }
    };
    if let Some(error) = value.get("error").and_then(|v| v.as_str()) {
        return match error {
            "authorization_pending" => TokenPoll::Pending,
            "slow_down" => TokenPoll::SlowDown,
            other => {
                TokenPoll::Failed(CoreError::auth(error_codes::microsoft_oauth_message(other)))
            }
        };
    }
    match serde_json::from_value::<TokenResponse>(value) {
        Ok(token) if !token.access_token.is_empty() => TokenPoll::Success(token),
        Ok(_) => TokenPoll::Failed(CoreError::auth("令牌接口响应缺少 access_token")),
        Err(_) => {
            if (500..600).contains(&status) {
                TokenPoll::Retry(CoreError::network(format!(
                    "令牌接口服务端错误（HTTP {status}）"
                )))
            } else if (400..500).contains(&status) {
                TokenPoll::Failed(CoreError::auth(format!(
                    "令牌接口拒绝了请求（HTTP {status}）"
                )))
            } else {
                TokenPoll::Retry(CoreError::network(format!(
                    "令牌接口响应异常（HTTP {status}）"
                )))
            }
        }
    }
}

/// 解析刷新令牌响应；响应未携带新的 refresh_token 时沿用 `old_refresh_token`。
pub fn parse_refresh_response(
    status: u16,
    body: &str,
    old_refresh_token: &str,
) -> CoreResult<TokenResponse> {
    if (200..300).contains(&status) {
        let mut token: TokenResponse = serde_json::from_str(body)
            .map_err(|e| CoreError::auth(format!("刷新响应解析失败：{e}")))?;
        if token.refresh_token.is_empty() {
            token.refresh_token = old_refresh_token.to_string();
        }
        return Ok(token);
    }
    let error_code = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string));
    match error_code {
        Some(code) => Err(CoreError::auth(error_codes::microsoft_oauth_message(&code))),
        None => Err(CoreError::auth(format!(
            "刷新微软令牌失败（HTTP {status}）{}",
            error_codes::message_suffix(error_codes::extract_server_message(body).as_deref())
        ))),
    }
}

/// 解析 XBL 认证响应。
pub fn parse_xbl(status: u16, body: &str) -> CoreResult<XboxAuth> {
    if !(200..300).contains(&status) {
        return Err(CoreError::auth(format!(
            "Xbox Live 认证失败（HTTP {status}）{}",
            error_codes::message_suffix(error_codes::extract_server_message(body).as_deref())
        )));
    }
    let model: XboxTokenResponse = serde_json::from_str(body)
        .map_err(|e| CoreError::auth(format!("Xbox Live 响应解析失败：{e}")))?;
    let uhs = model
        .display_claims
        .and_then(|claims| claims.xui.into_iter().next())
        .map(|claim| claim.uhs)
        .filter(|uhs| !uhs.is_empty())
        .ok_or_else(|| CoreError::auth("Xbox Live 响应缺少 uhs"))?;
    if model.token.is_empty() {
        return Err(CoreError::auth("Xbox Live 响应缺少 Token"));
    }
    Ok(XboxAuth {
        token: model.token,
        uhs,
    })
}

/// 解析 XSTS 授权响应；`XErr` 错误码转换为中文说明。
///
/// XSTS 响应缺少 uhs 时回退到 `fallback_uhs`（即 XBL 阶段得到的 uhs）。
pub fn parse_xsts(status: u16, body: &str, fallback_uhs: &str) -> CoreResult<XboxAuth> {
    if (200..300).contains(&status) {
        let model: XboxTokenResponse = serde_json::from_str(body)
            .map_err(|e| CoreError::auth(format!("XSTS 响应解析失败：{e}")))?;
        let uhs = model
            .display_claims
            .as_ref()
            .and_then(|claims| claims.xui.first())
            .map(|claim| claim.uhs.clone())
            .filter(|uhs| !uhs.is_empty())
            .unwrap_or_else(|| fallback_uhs.to_string());
        if model.token.is_empty() {
            return Err(CoreError::auth("XSTS 响应缺少 Token"));
        }
        return Ok(XboxAuth {
            token: model.token,
            uhs,
        });
    }
    let xerr = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("XErr").cloned())
        .and_then(xerr_as_i64);
    match xerr {
        Some(code) => Err(CoreError::auth(error_codes::xsts_message(code))),
        None => Err(CoreError::auth(format!(
            "XSTS 授权失败（HTTP {status}）{}",
            error_codes::message_suffix(error_codes::extract_server_message(body).as_deref())
        ))),
    }
}

/// XErr 在响应里可能是数字或字符串。
fn xerr_as_i64(value: serde_json::Value) -> Option<i64> {
    match value {
        serde_json::Value::Number(number) => number.as_i64(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// 解析 Minecraft 服务登录响应。
pub fn parse_mc_login(status: u16, body: &str) -> CoreResult<McToken> {
    if (200..300).contains(&status) {
        return serde_json::from_str(body)
            .map_err(|e| CoreError::auth(format!("Minecraft 登录响应解析失败：{e}")));
    }
    Err(CoreError::auth(mc_login_message(status, body)))
}

/// 依据状态码与响应体生成 Minecraft 登录失败的用户可读信息（不含令牌）。
fn mc_login_message(status: u16, body: &str) -> String {
    if status == 429 {
        "Minecraft 登录过于频繁，请稍后再试。".to_string()
    } else if status == 403
        && body
            .to_ascii_lowercase()
            .contains("invalid app registration")
    {
        // 403 有两种含义：应用注册无效（client_id 未获 Mojang 认可）与 IP 被禁，
        // 必须区分，避免误导用户去换网络
        "启动器的应用注册未被 Minecraft 服务认可（Invalid app registration），与当前网络无关；请检查微软登录配置中的 client_id。".to_string()
    } else if status == 403 {
        "Minecraft 服务拒绝了登录请求（当前网络环境可能被限制）。".to_string()
    } else {
        format!(
            "Minecraft 登录失败（HTTP {status}）{}",
            error_codes::message_suffix(error_codes::extract_server_message(body).as_deref())
        )
    }
}

/// 解析 Minecraft 玩家档案响应；404 → 未购买 Minecraft 的明确错误。
pub fn parse_profile(status: u16, body: &str) -> CoreResult<McProfile> {
    match status {
        200 => serde_json::from_str(body)
            .map_err(|e| CoreError::auth(format!("Minecraft 档案解析失败：{e}"))),
        404 => Err(CoreError::auth(
            "未找到 Minecraft 档案：该微软账号可能尚未购买 Minecraft。",
        )),
        401 | 403 => Err(CoreError::auth(
            "Minecraft 访问令牌无效或已过期，请重新登录。",
        )),
        other => Err(CoreError::auth(format!(
            "获取 Minecraft 档案失败（HTTP {other}）{}",
            error_codes::message_suffix(error_codes::extract_server_message(body).as_deref())
        ))),
    }
}

// ---------- 令牌刷新器 ----------

/// 微软账号令牌刷新器：刷新令牌 → 完整 XBL/XSTS/Minecraft 链路 → 写回凭据仓。
#[derive(Clone, Debug)]
pub struct MicrosoftTokenRefresher {
    auth: MicrosoftAuth,
}

impl MicrosoftTokenRefresher {
    /// 创建刷新器（与 [`MicrosoftAuth`] 共用同一 client_id 配置）。
    pub fn new(http: reqwest::Client, client_id: impl Into<String>) -> Self {
        Self {
            auth: MicrosoftAuth::new(http, client_id),
        }
    }
}

#[async_trait]
impl TokenRefresh for MicrosoftTokenRefresher {
    fn kind(&self) -> &'static str {
        KIND_MICROSOFT
    }

    fn needs_refresh(&self, account: &AccountRow, now_millis: i64) -> bool {
        let extra = AccountExtra::parse(&account.extra);
        match extra.expires_at {
            Some(expires_at) => expires_at - REFRESH_MARGIN_MILLIS <= now_millis,
            None => true,
        }
    }

    async fn refresh(
        &self,
        account: &AccountRow,
        secrets: &SecretsStore,
    ) -> CoreResult<Option<i64>> {
        let refresh_token = secrets
            .get(&ms_refresh_key(&account.uuid))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| CoreError::auth("缺少微软刷新令牌，请重新登录该账号"))?;
        let login = self.auth.refresh_full(&refresh_token).await?;
        secrets.set(ms_refresh_key(&account.uuid), login.refresh_token.clone())?;
        secrets.set(
            ms_access_key(&account.uuid),
            login.mc_token.access_token.clone(),
        )?;
        Ok(Some(now_millis() + login.mc_token.expires_in as i64 * 1000))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE_CODE_JSON: &str = r#"{
        "device_code": "FAKE_DEVICE_CODE_XYZ",
        "user_code": "ABCD-EFGH",
        "verification_uri": "https://www.microsoft.com/link",
        "expires_in": 900,
        "interval": 5,
        "message": "要登录，请在浏览器中打开该网址并输入代码"
    }"#;

    const TOKEN_SUCCESS_JSON: &str = r#"{
        "token_type": "Bearer",
        "scope": "XboxLive.signin offline_access",
        "expires_in": 3599,
        "access_token": "FAKE-MS-ACCESS",
        "refresh_token": "FAKE-MS-REFRESH"
    }"#;

    const XBL_JSON: &str = r#"{
        "IssueInstant": "2026-01-01T00:00:00Z",
        "NotAfter": "2026-01-02T00:00:00Z",
        "Token": "FAKE-XBL-TOKEN",
        "DisplayClaims": { "xui": [ { "uhs": "1234567890" } ] }
    }"#;

    const XSTS_JSON: &str = r#"{
        "IssueInstant": "2026-01-01T00:00:00Z",
        "NotAfter": "2026-01-02T00:00:00Z",
        "Token": "FAKE-XSTS-TOKEN",
        "DisplayClaims": { "xui": [ { "uhs": "1234567890" } ] }
    }"#;

    const MC_TOKEN_JSON: &str = r#"{
        "username": "uuid-login",
        "roles": [],
        "access_token": "FAKE-MC-ACCESS",
        "token_type": "Bearer",
        "expires_in": 86400
    }"#;

    const MC_PROFILE_JSON: &str = r#"{
        "id": "a1b2c3d4e5f601728a9b0c1d2e3f4a5b",
        "name": "Steve",
        "skins": [
            { "id": "6a6e65e5-76dd-4c3c-a625-162924514568", "state": "ACTIVE",
              "url": "https://textures.example.com/skin.png", "variant": "CLASSIC" },
            { "id": "0b0b0b0b-0b0b-0b0b-0b0b-0b0b0b0b0b0b", "state": "INACTIVE",
              "url": "https://textures.example.com/old.png", "variant": "SLIM" }
        ],
        "capes": [
            { "id": "1c1c1c1c-1c1c-1c1c-1c1c-1c1c1c1c1c1c", "state": "ACTIVE",
              "url": "https://textures.example.com/cape.png", "alias": "Migrator" }
        ]
    }"#;

    #[test]
    fn parse_device_code_fixture() {
        let model = parse_device_code(200, DEVICE_CODE_JSON).unwrap();
        assert_eq!(model.device_code, "FAKE_DEVICE_CODE_XYZ");
        assert_eq!(model.user_code, "ABCD-EFGH");
        assert_eq!(model.verification_uri, "https://www.microsoft.com/link");
        assert_eq!(model.expires_in, 900);
        assert_eq!(model.interval, 5);
        assert!(model.message.is_some());
    }

    #[test]
    fn device_code_rejects_errors_and_missing_fields() {
        let err = parse_device_code(400, r#"{"error":"invalid_client"}"#).unwrap_err();
        assert!(err.to_string().contains("client_id"));
        assert!(parse_device_code(200, r#"{"user_code":"X"}"#).is_err());
    }

    #[test]
    fn token_poll_outcomes() {
        assert!(matches!(
            parse_token_poll(400, r#"{"error":"authorization_pending"}"#),
            TokenPoll::Pending
        ));
        assert!(matches!(
            parse_token_poll(400, r#"{"error":"slow_down"}"#),
            TokenPoll::SlowDown
        ));
        match parse_token_poll(200, TOKEN_SUCCESS_JSON) {
            TokenPoll::Success(token) => {
                assert_eq!(token.access_token, "FAKE-MS-ACCESS");
                assert_eq!(token.refresh_token, "FAKE-MS-REFRESH");
                assert_eq!(token.expires_in, 3599);
            }
            other => panic!("期望 Success，实际 {other:?}"),
        }
        match parse_token_poll(400, r#"{"error":"expired_token"}"#) {
            TokenPoll::Failed(err) => assert!(err.to_string().contains("设备码已过期")),
            other => panic!("期望 Failed，实际 {other:?}"),
        }
        // 响应体不是 JSON 的 5xx → 可重试
        assert!(matches!(
            parse_token_poll(503, "gateway timeout"),
            TokenPoll::Retry(_)
        ));
        // 非 JSON 的 4xx → 确定性失败
        assert!(matches!(
            parse_token_poll(418, "teapot"),
            TokenPoll::Failed(_)
        ));
    }

    #[test]
    fn parse_xbl_and_xsts() {
        let xbl = parse_xbl(200, XBL_JSON).unwrap();
        assert_eq!(xbl.token, "FAKE-XBL-TOKEN");
        assert_eq!(xbl.uhs, "1234567890");

        let xsts = parse_xsts(200, XSTS_JSON, "fallback-uhs").unwrap();
        assert_eq!(xsts.token, "FAKE-XSTS-TOKEN");
        assert_eq!(xsts.uhs, "1234567890");

        // XSTS 响应缺少 uhs 时回退到 XBL 的 uhs
        let fallback = parse_xsts(200, r#"{"Token":"T"}"#, "fallback-uhs").unwrap();
        assert_eq!(fallback.uhs, "fallback-uhs");

        assert!(parse_xbl(401, r#"{"Message":"denied"}"#).is_err());
    }

    #[test]
    fn xsts_error_codes_are_human_readable() {
        for (xerr, keyword) in [
            (2148916227_i64, "封禁"),
            (2148916233, "档案"),
            (2148916238, "儿童"),
        ] {
            let body = format!(r#"{{"Identity":"0","XErr":{xerr},"Message":""}}"#);
            let err = parse_xsts(401, &body, "").unwrap_err();
            assert!(
                err.to_string().contains(keyword),
                "XErr {xerr} 的信息缺少「{keyword}」"
            );
        }
        // XErr 也接受字符串形式
        let str_body = r#"{"XErr":"2148916233"}"#;
        assert!(parse_xsts(401, str_body, "")
            .unwrap_err()
            .to_string()
            .contains("档案"));
        // 未知错误码 → 通用信息，且不回显响应体
        let err = parse_xsts(401, r#"{"XErr":99999999,"Secret":"FAKE-XSTS"}"#, "").unwrap_err();
        assert!(!err.to_string().contains("FAKE-XSTS"));
    }

    #[test]
    fn mc_login_and_profile() {
        let token = parse_mc_login(200, MC_TOKEN_JSON).unwrap();
        assert_eq!(token.access_token, "FAKE-MC-ACCESS");
        assert_eq!(token.expires_in, 86400);

        let msg = parse_mc_login(
            403,
            "Invalid app registration, see https://aka.ms/AppRegInfo",
        )
        .unwrap_err()
        .to_string();
        assert!(msg.contains("应用注册"), "403 应提示应用注册问题：{msg}");
        assert!(parse_mc_login(429, "{}")
            .unwrap_err()
            .to_string()
            .contains("频繁"));

        let profile = parse_profile(200, MC_PROFILE_JSON).unwrap();
        assert_eq!(profile.name, "Steve");
        assert_eq!(profile.skins.len(), 2);
        assert_eq!(profile.capes.len(), 1);
        assert_eq!(
            profile.active_skin().and_then(|s| s.variant.as_deref()),
            Some("CLASSIC")
        );
        assert_eq!(
            profile.active_cape().and_then(|c| c.alias.as_deref()),
            Some("Migrator")
        );

        assert!(parse_profile(404, "{}")
            .unwrap_err()
            .to_string()
            .contains("未购买"));
        assert!(parse_profile(401, "{}")
            .unwrap_err()
            .to_string()
            .contains("重新登录"));
    }

    #[test]
    fn refresh_keeps_old_token_when_missing() {
        let token = parse_refresh_response(
            200,
            r#"{"access_token":"NEW-AT","expires_in":100}"#,
            "OLD-RT",
        )
        .unwrap();
        assert_eq!(token.access_token, "NEW-AT");
        assert_eq!(token.refresh_token, "OLD-RT");

        let err =
            parse_refresh_response(400, r#"{"error":"invalid_grant"}"#, "OLD-RT").unwrap_err();
        assert!(err.to_string().contains("重新登录"));
        // 错误信息不得回显旧刷新令牌
        assert!(!err.to_string().contains("OLD-RT"));
    }

    #[test]
    fn debug_outputs_never_contain_tokens() {
        let token: TokenResponse = serde_json::from_str(TOKEN_SUCCESS_JSON).unwrap();
        let debug = format!("{token:?}");
        assert!(!debug.contains("FAKE-MS-ACCESS"));
        assert!(!debug.contains("FAKE-MS-REFRESH"));
        assert!(debug.contains("3599"));

        let xsts = parse_xsts(200, XSTS_JSON, "").unwrap();
        assert!(!format!("{xsts:?}").contains("FAKE-XSTS-TOKEN"));
        assert!(format!("{xsts:?}").contains("1234567890")); // uhs 可展示

        let device = parse_device_code(200, DEVICE_CODE_JSON).unwrap();
        assert!(!format!("{device:?}").contains("FAKE_DEVICE_CODE_XYZ"));
        assert!(format!("{device:?}").contains("ABCD-EFGH"));
    }
}
