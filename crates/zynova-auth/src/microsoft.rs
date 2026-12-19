//! Microsoft 账号登录：OAuth 设备码流程 + Xbox Live / XSTS + Minecraft 服务。
//!
//! 标准流程（[`MicrosoftAuth`] 的各方法按序对应）：
//! 1. [`MicrosoftAuth::begin_device_code`]：向 `consumers` 租户申请设备码，
//!    把 `user_code` 与 `verification_uri` 展示给用户；
//! 2. [`MicrosoftAuth::wait_for_token`]：按服务端给出的间隔轮询令牌端点，
//!    `authorization_pending` 时继续等待，`expired_token` /
//!    `authorization_declined` 时给出明确错误；
//! 3. [`MicrosoftAuth::xbl_authenticate`]：用 `d=<access_token>` 走 Xbox Live
//!    用户认证，得到用户令牌与 UHS；
//! 4. [`MicrosoftAuth::xsts_authorize`]：用 `t=<xbl_token>` 走 XSTS 授权
//!    （RelyingParty 为 Minecraft 服务），失败时按 `XErr` 错误码映射为人话；
//! 5. [`MicrosoftAuth::login_with_xbox`]：用 `XBL3.0 x=<uhs>;<xsts_token>`
//!    换取 Minecraft 游戏令牌；
//! 6. [`MicrosoftAuth::fetch_profile`]：读取玩家档案，404 表示未购买 Minecraft。
//!
//! 安全约束：所有令牌只存在于返回值与凭据仓（SecretsStore）里，
//! 日志与错误信息一律不携带令牌或设备码。

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zynova_core::{now_millis, CoreError, CoreResult};

use crate::error_codes::{describe, describe_oauth_error};

const DEVICE_CODE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const XBL_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_URL: &str = "https://xsts.auth.xboxlive.com/authorize";
const MC_LOGIN_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
const MC_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
const OAUTH_SCOPE: &str = "XboxLive.signin offline_access";
const DEVICE_CODE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
const REFRESH_GRANT_TYPE: &str = "refresh_token";
const XBL_RELYING_PARTY: &str = "http://auth.xboxlive.com";
const XSTS_RELYING_PARTY: &str = "rp://api.minecraftservices.com/";

/// 把 `reqwest` 的传输层错误转成 [`CoreError::Network`]。
///
/// 请求 URL 不携带任何令牌，错误文本可以安全展示。
pub(crate) fn net_err(e: reqwest::Error) -> CoreError {
    CoreError::network(format!("网络请求失败: {e}"))
}

/// 设备码申请结果。`user_code` 与 `verification_uri` 需要展示给用户；
/// `device_code` 属于敏感凭据，不要打印。
#[derive(Clone, Deserialize)]
pub struct DeviceCodeResponse {
    /// 设备码（敏感，仅用于轮询令牌端点）。
    pub device_code: String,
    /// 展示给用户、让其输入到浏览器的短代码。
    pub user_code: String,
    /// 用户需要打开的验证页面。
    pub verification_uri: String,
    /// 设备码有效期（秒）。
    #[serde(default)]
    pub expires_in: i64,
    /// 建议的轮询间隔（秒）。
    #[serde(default)]
    pub interval: i64,
    /// 服务端附带的提示文案（可展示，可缺省）。
    pub message: Option<String>,
}

impl DeviceCodeResponse {
    /// 给用户看的一句提示（只含验证地址与用户码，不含 device_code）。
    pub fn user_hint(&self) -> String {
        format!(
            "请打开 {} 并输入代码 {} 完成登录",
            self.verification_uri, self.user_code
        )
    }
}

/// OAuth 令牌响应（设备码轮询与刷新令牌共用）。
#[derive(Clone, Deserialize)]
pub struct TokenResponse {
    /// Microsoft OAuth 访问令牌（敏感）。
    pub access_token: String,
    /// 刷新令牌（敏感）；仅首次授权或服务端轮换时返回。
    pub refresh_token: Option<String>,
    /// access_token 有效期（秒）。
    #[serde(default)]
    pub expires_in: i64,
}

/// Minecraft 服务登录响应（敏感）。
#[derive(Clone, Deserialize)]
pub struct McAuthResponse {
    /// Minecraft 游戏访问令牌（用于启动与读档案）。
    pub access_token: String,
    /// 有效期（秒）。
    #[serde(default)]
    pub expires_in: i64,
}

/// Minecraft 玩家档案（公开信息，可展示）。
#[derive(Debug, Clone, Deserialize)]
pub struct McProfile {
    /// 玩家 UUID（无连字符的字符串形式）。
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

/// 皮肤条目。
#[derive(Debug, Clone, Deserialize)]
pub struct McSkin {
    /// 皮肤 ID。
    #[serde(default)]
    pub id: String,
    /// ACTIVE / INACTIVE。
    #[serde(default)]
    pub state: String,
    /// 皮肤贴图 URL。
    #[serde(default)]
    pub url: String,
    /// classic（宽臂）/ slim（细臂）。
    #[serde(default)]
    pub variant: String,
}

/// 披风条目。
#[derive(Debug, Clone, Deserialize)]
pub struct McCape {
    /// 披风 ID。
    #[serde(default)]
    pub id: String,
    /// ACTIVE / INACTIVE。
    #[serde(default)]
    pub state: String,
    /// 披风贴图 URL。
    #[serde(default)]
    pub url: String,
    /// 披风别名。
    #[serde(default)]
    pub alias: String,
}

/// Xbox Live 用户令牌 + 用户哈希（UHS）。
#[derive(Clone)]
pub struct XblUserToken {
    /// Xbox Live 用户令牌（敏感）。
    pub token: String,
    /// 用户哈希（User Hash），与 XSTS 令牌配套使用。
    pub uhs: String,
}

/// XSTS 会话令牌 + 用户哈希（UHS）。
#[derive(Clone)]
pub struct XstsToken {
    /// XSTS 令牌（敏感），用于换取 Minecraft 令牌。
    pub token: String,
    /// 用户哈希（User Hash）。
    pub uhs: String,
}

/// 一次完整登录得到的结果：Minecraft 令牌 + 玩家档案。
#[derive(Clone)]
pub struct MicrosoftSession {
    /// Minecraft 游戏访问令牌（敏感）。
    pub access_token: String,
    /// Microsoft OAuth 刷新令牌（敏感），用于续期。
    pub refresh_token: Option<String>,
    /// Minecraft 令牌过期时间（Unix 毫秒）。
    pub expires_at_millis: i64,
    /// 玩家档案。
    pub profile: McProfile,
}

/// Xbox Live / XSTS 请求体（两者结构相同）。
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XblAuthRequest<'a> {
    properties: XblAuthProperties<'a>,
    relying_party: &'a str,
    token_type: &'a str,
}

/// [`XblAuthRequest`] 的 Properties 部分。
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XblAuthProperties<'a> {
    auth_method: &'a str,
    site_name: &'a str,
    rps_ticket: String,
}

/// Xbox Live / XSTS 响应体。
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct XblTokenResponse {
    token: String,
    display_claims: XblDisplayClaims,
}

/// DisplayClaims 包装。
#[derive(Deserialize)]
struct XblDisplayClaims {
    /// 用户声明列表（字段名固定为小写 `xui`）。
    #[serde(rename = "xui")]
    xui: Vec<XuiClaim>,
}

/// 单个用户声明。
#[derive(Deserialize)]
struct XuiClaim {
    uhs: String,
}

/// XSTS 拒绝时的响应体（含 XErr 错误码）。
#[derive(Deserialize)]
struct XstsErrorBody {
    #[serde(rename = "XErr", default)]
    xerr: Option<u64>,
}

/// 令牌端点单次请求的结果。
enum TokenOutcome {
    /// 成功拿到令牌。
    Done(TokenResponse),
    /// OAuth 层错误（响应体 `error` 字段），如 authorization_pending。
    OAuthError(String),
    /// 传输层 / 解析层失败。
    Failed(CoreError),
}

/// Microsoft 登录流程。`client_id` 来自应用设置；所有网络请求走传入的
/// [`reqwest::Client`]。
pub struct MicrosoftAuth<'a> {
    http: &'a reqwest::Client,
    client_id: String,
}

impl<'a> MicrosoftAuth<'a> {
    /// 创建流程。`client_id` 为空时直接报错，提示先去设置里填写。
    pub fn new(http: &'a reqwest::Client, client_id: impl Into<String>) -> CoreResult<Self> {
        let client_id = client_id.into();
        if client_id.trim().is_empty() {
            return Err(CoreError::auth(
                "请先在设置中填写 Microsoft OAuth Client ID",
            ));
        }
        Ok(Self {
            http,
            client_id: client_id.trim().to_string(),
        })
    }

    /// 第 1 步：申请设备码。
    pub async fn begin_device_code(&self) -> CoreResult<DeviceCodeResponse> {
        let body = form_urlencoded(&[
            ("client_id", self.client_id.as_str()),
            ("scope", OAUTH_SCOPE),
        ]);
        let resp = self
            .http
            .post(DEVICE_CODE_URL)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .map_err(net_err)?;
        let status = resp.status();
        let text = resp.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(CoreError::auth(format!(
                "申请设备码失败（HTTP {status}）: {}",
                oauth_error_text(&text)
            )));
        }
        serde_json::from_str(&text).map_err(|_| CoreError::auth("设备码响应解析失败"))
    }

    /// 第 2 步：轮询令牌端点，直到用户完成授权或设备码过期。
    ///
    /// 轮询节奏以服务端返回的 `interval` 为准；`slow_down` 时自动再加 5 秒。
    pub async fn wait_for_token(
        &self,
        device_code: &DeviceCodeResponse,
    ) -> CoreResult<TokenResponse> {
        let mut interval = Duration::from_secs(device_code.interval.clamp(1, 60) as u64);
        let deadline =
            Instant::now() + Duration::from_secs(device_code.expires_in.clamp(1, 86_400) as u64);
        loop {
            tokio::time::sleep(interval).await;
            if Instant::now() >= deadline {
                return Err(CoreError::auth("设备码已过期，请重新发起登录"));
            }
            let body = form_urlencoded(&[
                ("grant_type", DEVICE_CODE_GRANT_TYPE),
                ("client_id", self.client_id.as_str()),
                ("device_code", device_code.device_code.as_str()),
            ]);
            match self.request_token(body).await {
                TokenOutcome::Done(token) => {
                    tracing::info!("Microsoft 设备码授权完成，已取得令牌");
                    return Ok(token);
                }
                TokenOutcome::OAuthError(e) if e == "authorization_pending" => {}
                TokenOutcome::OAuthError(e) if e == "slow_down" => {
                    interval += Duration::from_secs(5);
                }
                TokenOutcome::OAuthError(e) => return Err(oauth_error_to_core(&e)),
                TokenOutcome::Failed(e) => return Err(e),
            }
        }
    }

    /// 用 refresh_token 换取新令牌。服务端可能轮换刷新令牌：
    /// 响应里带了新的就以新的为准，没带则沿用旧的。
    pub async fn refresh_token(&self, refresh_token: &str) -> CoreResult<TokenResponse> {
        if refresh_token.trim().is_empty() {
            return Err(CoreError::auth("没有可用的刷新令牌，请重新登录"));
        }
        let body = form_urlencoded(&[
            ("grant_type", REFRESH_GRANT_TYPE),
            ("client_id", self.client_id.as_str()),
            ("refresh_token", refresh_token),
        ]);
        match self.request_token(body).await {
            TokenOutcome::Done(token) => Ok(token),
            TokenOutcome::OAuthError(e) => Err(oauth_error_to_core(&e)),
            TokenOutcome::Failed(e) => Err(e),
        }
    }

    /// 第 3 步：Xbox Live 用户认证。`ms_access_token` 是 Microsoft OAuth 的
    /// access_token（以 `d=<token>` 形式发送，不落日志）。
    pub async fn xbl_authenticate(&self, ms_access_token: &str) -> CoreResult<XblUserToken> {
        let request = XblAuthRequest {
            properties: XblAuthProperties {
                auth_method: "RPS",
                site_name: "user.auth.xboxlive.com",
                rps_ticket: format!("d={ms_access_token}"),
            },
            relying_party: XBL_RELYING_PARTY,
            token_type: "JWT",
        };
        tracing::info!("正在请求 Xbox Live 用户令牌");
        let resp = self
            .http
            .post(XBL_URL)
            .json(&request)
            .send()
            .await
            .map_err(net_err)?;
        let status = resp.status();
        let text = resp.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(CoreError::auth(format!(
                "Xbox Live 认证失败（HTTP {status}）"
            )));
        }
        let parsed: XblTokenResponse = serde_json::from_str(&text)
            .map_err(|_| CoreError::auth("Xbox Live 响应格式异常，无法取得用户令牌"))?;
        let uhs = parsed
            .display_claims
            .xui
            .first()
            .map(|claim| claim.uhs.clone())
            .ok_or_else(|| CoreError::auth("Xbox Live 响应缺少用户标识（UHS）"))?;
        Ok(XblUserToken {
            token: parsed.token,
            uhs,
        })
    }

    /// 第 4 步：XSTS 授权（RelyingParty 为 Minecraft 服务）。授权被拒绝时，
    /// 按 `XErr`（优先响应体，其次 `X-Err` 响应头）映射成人话错误。
    pub async fn xsts_authorize(&self, xbl_token: &str) -> CoreResult<XstsToken> {
        let request = XblAuthRequest {
            properties: XblAuthProperties {
                auth_method: "RPS",
                site_name: "user.auth.xboxlive.com",
                rps_ticket: format!("t={xbl_token}"),
            },
            relying_party: XSTS_RELYING_PARTY,
            token_type: "JWT",
        };
        tracing::info!("正在请求 XSTS 会话令牌");
        let resp = self
            .http
            .post(XSTS_URL)
            .json(&request)
            .send()
            .await
            .map_err(net_err)?;
        let status = resp.status();
        let xerr_header = resp
            .headers()
            .get("X-Err")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let text = resp.text().await.map_err(net_err)?;
        if !status.is_success() {
            let xerr = serde_json::from_str::<XstsErrorBody>(&text)
                .ok()
                .and_then(|body| body.xerr)
                .or(xerr_header);
            if let Some(code) = xerr {
                if let Some(message) = describe(code) {
                    return Err(CoreError::auth(message));
                }
                return Err(CoreError::auth(format!("Xbox 授权被拒绝（错误码 {code}）")));
            }
            return Err(CoreError::auth(format!("XSTS 授权失败（HTTP {status}）")));
        }
        let parsed: XblTokenResponse = serde_json::from_str(&text)
            .map_err(|_| CoreError::auth("XSTS 响应格式异常，无法取得会话令牌"))?;
        let uhs = parsed
            .display_claims
            .xui
            .first()
            .map(|claim| claim.uhs.clone())
            .ok_or_else(|| CoreError::auth("XSTS 响应缺少用户标识（UHS）"))?;
        Ok(XstsToken {
            token: parsed.token,
            uhs,
        })
    }

    /// 第 5 步：用 XSTS 令牌换取 Minecraft 游戏令牌。
    pub async fn login_with_xbox(&self, xsts: &XstsToken) -> CoreResult<McAuthResponse> {
        #[derive(Serialize)]
        struct McLoginRequest {
            #[serde(rename = "identityToken")]
            identity_token: String,
        }
        let request = McLoginRequest {
            identity_token: format!("XBL3.0 x={};{}", xsts.uhs, xsts.token),
        };
        let resp = self
            .http
            .post(MC_LOGIN_URL)
            .json(&request)
            .send()
            .await
            .map_err(net_err)?;
        let status = resp.status();
        let text = resp.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(CoreError::auth(format!(
                "Minecraft 登录失败（HTTP {status}）"
            )));
        }
        let parsed: McAuthResponse = serde_json::from_str(&text)
            .map_err(|_| CoreError::auth("Minecraft 登录响应格式异常"))?;
        if parsed.access_token.is_empty() {
            return Err(CoreError::auth("Minecraft 登录响应缺少访问令牌"));
        }
        Ok(parsed)
    }

    /// 第 6 步：读取 Minecraft 玩家档案。HTTP 404 表示该账号没有
    /// Java 版档案（通常为未购买 Minecraft）。
    pub async fn fetch_profile(&self, mc_access_token: &str) -> CoreResult<McProfile> {
        let resp = self
            .http
            .get(MC_PROFILE_URL)
            .bearer_auth(mc_access_token)
            .send()
            .await
            .map_err(net_err)?;
        let status = resp.status();
        if status.as_u16() == 404 {
            return Err(CoreError::auth(
                "未购买 Minecraft：该账号没有 Minecraft Java 版档案",
            ));
        }
        let text = resp.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(CoreError::auth(format!(
                "读取 Minecraft 档案失败（HTTP {status}）"
            )));
        }
        serde_json::from_str(&text).map_err(|_| CoreError::auth("Minecraft 档案响应格式异常"))
    }

    /// 一次完整登录：等待设备码授权 → XBL → XSTS → Minecraft 令牌 → 档案。
    pub async fn login(&self, device_code: &DeviceCodeResponse) -> CoreResult<MicrosoftSession> {
        let token = self.wait_for_token(device_code).await?;
        self.exchange(&token).await
    }

    /// 用已取得的 OAuth 令牌走 XBL → XSTS → Minecraft → 档案
    /// （首次登录与刷新令牌之后共用）。
    pub async fn exchange(&self, token: &TokenResponse) -> CoreResult<MicrosoftSession> {
        let xbl = self.xbl_authenticate(&token.access_token).await?;
        let xsts = self.xsts_authorize(&xbl.token).await?;
        let mc = self.login_with_xbox(&xsts).await?;
        let profile = self.fetch_profile(&mc.access_token).await?;
        Ok(MicrosoftSession {
            expires_at_millis: now_millis() + mc.expires_in.saturating_mul(1000),
            access_token: mc.access_token,
            refresh_token: token.refresh_token.clone(),
            profile,
        })
    }

    /// 向令牌端点发起一次请求（设备码轮询与刷新共用）。
    async fn request_token(&self, form_body: String) -> TokenOutcome {
        let resp = match self
            .http
            .post(TOKEN_URL)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(form_body)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return TokenOutcome::Failed(net_err(e)),
        };
        let status = resp.status();
        let text = match resp.text().await {
            Ok(t) => t,
            Err(e) => return TokenOutcome::Failed(net_err(e)),
        };
        #[derive(Deserialize)]
        struct RawToken {
            #[serde(default)]
            access_token: String,
            #[serde(default)]
            refresh_token: Option<String>,
            #[serde(default)]
            expires_in: i64,
            #[serde(default)]
            error: String,
        }
        let raw: RawToken = match serde_json::from_str(&text) {
            Ok(r) => r,
            Err(_) => {
                return TokenOutcome::Failed(CoreError::auth(format!(
                    "令牌响应解析失败（HTTP {status}）"
                )))
            }
        };
        if !raw.error.is_empty() {
            return TokenOutcome::OAuthError(raw.error);
        }
        if raw.access_token.is_empty() {
            return TokenOutcome::Failed(CoreError::auth("令牌响应缺少访问令牌"));
        }
        TokenOutcome::Done(TokenResponse {
            access_token: raw.access_token,
            refresh_token: raw.refresh_token,
            expires_in: raw.expires_in,
        })
    }
}

/// 把 OAuth `error` 字段转成用户可读错误。
fn oauth_error_to_core(error: &str) -> CoreError {
    match describe_oauth_error(error) {
        Some(message) => CoreError::auth(message),
        None => CoreError::auth(format!("Microsoft 授权失败（{error}），请重试")),
    }
}

/// 从错误响应体提取人话错误（不回显原始报文）。
fn oauth_error_text(text: &str) -> String {
    #[derive(Deserialize)]
    struct OAuthErrorBody {
        #[serde(default)]
        error: String,
        #[serde(default)]
        error_description: String,
    }
    match serde_json::from_str::<OAuthErrorBody>(text) {
        Ok(parsed) => match describe_oauth_error(&parsed.error) {
            Some(message) => message.to_string(),
            None if !parsed.error_description.is_empty() => parsed.error_description,
            None => parsed.error,
        },
        Err(_) => "服务返回了无法解析的错误".to_string(),
    }
}

/// 手工做 `application/x-www-form-urlencoded` 编码
/// （不依赖 reqwest 的 form 能力，规则与 RFC 3986 unreserved 一致）。
fn form_urlencoded(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (index, (key, value)) in pairs.iter().enumerate() {
        if index > 0 {
            out.push('&');
        }
        push_encoded(&mut out, key);
        out.push('=');
        push_encoded(&mut out, value);
    }
    out
}

/// 把单个字符串按 form-urlencoded 规则追加到输出。
fn push_encoded(out: &mut String, s: &str) {
    for byte in s.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIX_DEVICE_CODE: &str = r#"{
        "device_code": "DAQABAA-device-secret",
        "user_code": "ABCD1234E",
        "verification_uri": "https://microsoft.com/link",
        "verification_uri_complete": "https://microsoft.com/link?otc=ABCD1234E",
        "expires_in": 900,
        "interval": 5,
        "message": "To sign in, use a web browser to open the page https://microsoft.com/link"
    }"#;

    #[test]
    fn parse_device_code_response() {
        let dc: DeviceCodeResponse = serde_json::from_str(FIX_DEVICE_CODE).unwrap();
        assert_eq!(dc.device_code, "DAQABAA-device-secret");
        assert_eq!(dc.user_code, "ABCD1234E");
        assert_eq!(dc.verification_uri, "https://microsoft.com/link");
        assert_eq!(dc.expires_in, 900);
        assert_eq!(dc.interval, 5);
        // 未知字段（verification_uri_complete）被宽容忽略
        let hint = dc.user_hint();
        assert!(hint.contains("https://microsoft.com/link"));
        assert!(hint.contains("ABCD1234E"));
        assert!(!hint.contains("DAQABAA-device-secret"));
    }

    #[test]
    fn parse_token_response() {
        let t: TokenResponse = serde_json::from_str(
            r#"{"token_type":"Bearer","scope":"XboxLive.signin","expires_in":3600,"access_token":"at-1","refresh_token":"rt-1"}"#,
        )
        .unwrap();
        assert_eq!(t.access_token, "at-1");
        assert_eq!(t.refresh_token.as_deref(), Some("rt-1"));
        assert_eq!(t.expires_in, 3600);
        // 缺少 refresh_token 也能解析
        let t2: TokenResponse =
            serde_json::from_str(r#"{"access_token":"at-2","expires_in":3600}"#).unwrap();
        assert!(t2.refresh_token.is_none());
    }

    #[test]
    fn parse_xbl_response() {
        let text = r#"{"IssueInstant":"2026-01-01T00:00:00Z","NotAfter":"2026-01-02T00:00:00Z","Token":"xbl-token-1","DisplayClaims":{"xui":[{"usr":"115","uhs":"uhs-1"}]}}"#;
        let parsed: XblTokenResponse = serde_json::from_str(text).unwrap();
        assert_eq!(parsed.token, "xbl-token-1");
        assert_eq!(parsed.display_claims.xui[0].uhs, "uhs-1");
        // 缺 Token 时应报错
        assert!(serde_json::from_str::<XblTokenResponse>("{}").is_err());
    }

    #[test]
    fn parse_xsts_error_body() {
        let text = r#"{"Identity":"0","XErr":2148916233,"Code":2148916233,"Message":""}"#;
        let parsed: XstsErrorBody = serde_json::from_str(text).unwrap();
        assert_eq!(parsed.xerr, Some(2148916233));
        assert!(describe(2148916233).unwrap().contains("儿童"));
    }

    #[test]
    fn parse_mc_auth_and_profile() {
        let mc: McAuthResponse = serde_json::from_str(
            r#"{"username":"someone","roles":[],"access_token":"mc-token","token_type":"Bearer","expires_in":86400}"#,
        )
        .unwrap();
        assert_eq!(mc.access_token, "mc-token");
        assert_eq!(mc.expires_in, 86400);

        let profile: McProfile = serde_json::from_str(
            r#"{
                "id":"b50ad385829d3141a2167e7d7539ba7f","name":"Notch",
                "skins":[{"id":"s1","state":"ACTIVE","url":"https://textures.example.com/1.png","variant":"classic"}],
                "capes":[{"id":"c1","state":"ACTIVE","url":"https://textures.example.com/c.png","alias":"minecon"}]
            }"#,
        )
        .unwrap();
        assert_eq!(profile.name, "Notch");
        assert_eq!(profile.skins.len(), 1);
        assert_eq!(profile.skins[0].variant, "classic");
        assert_eq!(profile.skins[0].state, "ACTIVE");
        assert_eq!(profile.capes.len(), 1);
        assert_eq!(profile.capes[0].alias, "minecon");
        // 空档案（skins / capes 缺省）
        let empty: McProfile = serde_json::from_str(r#"{"id":"x","name":"y"}"#).unwrap();
        assert!(empty.skins.is_empty() && empty.capes.is_empty());
    }

    #[test]
    fn form_encoding() {
        let encoded = form_urlencoded(&[
            ("grant_type", DEVICE_CODE_GRANT_TYPE),
            ("client_id", "00000000-0000-0000-0000-000000000000"),
            ("scope", OAUTH_SCOPE),
        ]);
        assert_eq!(
            encoded,
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code\
             &client_id=00000000-0000-0000-0000-000000000000\
             &scope=XboxLive.signin%20offline_access"
        );
    }

    #[test]
    fn oauth_error_text_prefers_known_mapping() {
        assert_eq!(
            oauth_error_text(r#"{"error":"authorization_pending","error_description":"wait"}"#),
            describe_oauth_error("authorization_pending").unwrap()
        );
        assert_eq!(
            oauth_error_text(r#"{"error":"weird_error","error_description":"详细原因"}"#),
            "详细原因"
        );
        assert!(oauth_error_text("not-json").contains("无法解析"));
    }

    #[test]
    fn empty_client_id_rejected() {
        let http = reqwest::Client::new();
        assert!(MicrosoftAuth::new(&http, "").is_err());
        assert!(MicrosoftAuth::new(&http, "   ").is_err());
        assert!(MicrosoftAuth::new(&http, "some-client-id").is_ok());
    }
}
