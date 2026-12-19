//! authlib-injector 外置登录：API 元信息、认证、校验、刷新与启动参数。
//!
//! 端点约定（`<server>` 为认证服务器 API 根地址，结尾的 `/` 会被规范化掉）：
//! - `GET  <server>/`：API 根信息（metaData / skinUrls，宽容解析）；
//! - `POST <server>/authserver/authenticate`：用户名密码认证；
//! - `POST <server>/authserver/validate`：校验令牌（204 = 有效）；
//! - `POST <server>/authserver/refresh`：刷新令牌。
//!
//! 安全约束：密码与令牌只用于请求本身，绝不写入日志或错误信息；
//! 令牌由 [`crate::manager::AccountManager`] 存入 SecretsStore。

use serde::{Deserialize, Serialize};
use zynova_core::{CoreError, CoreResult};

use crate::error_codes::describe_authlib_error;
use crate::microsoft::net_err;

/// 认证服务器 API 根信息（宽容解析：字段缺失不报错）。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AuthlibServerMeta {
    /// metaData 部分（服务器名、实现、皮肤域名等），可能缺失。
    #[serde(default, rename = "metaData")]
    pub meta_data: Option<AuthlibMetaData>,
    /// 根级 skinUrls 列表（可选）。
    #[serde(default, rename = "skinUrls")]
    pub skin_urls: Vec<String>,
}

/// metaData 部分。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthlibMetaData {
    /// 服务器显示名。
    pub server_name: Option<String>,
    /// 服务端实现名（如 blessing-skin-server）。
    pub implementation_name: Option<String>,
    /// 服务端实现版本。
    pub implementation_version: Option<String>,
    /// 皮肤域名白名单。
    #[serde(default)]
    pub skin_domains: Vec<String>,
}

/// authlib 玩家档案（`id` 为认证服务器发放的 UUID 字符串）。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AuthlibProfile {
    /// 玩家 UUID 字符串。
    pub id: String,
    /// 玩家名。
    pub name: String,
}

/// authlib 认证会话（含敏感令牌，不要打印）。
#[derive(Clone)]
pub struct AuthlibSession {
    /// 访问令牌（敏感）。
    pub access_token: String,
    /// 客户端令牌（validate / refresh 时必须携带同一个值）。
    pub client_token: String,
    /// 服务端为本次登录选中的角色（可能缺失）。
    pub selected_profile: Option<AuthlibProfile>,
    /// 该账号可用的全部角色。
    pub available_profiles: Vec<AuthlibProfile>,
}

/// 认证 / 刷新的响应体（成功与错误两种形态共用一个宽容结构）。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthlibAuthResponse {
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    client_token: String,
    selected_profile: Option<AuthlibProfile>,
    #[serde(default)]
    available_profiles: Vec<AuthlibProfile>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_message: Option<String>,
    code: Option<i64>,
}

/// 规范化认证服务器地址：必须是 http(s)，去掉结尾所有 `/`。
pub fn normalize_server_url(server_url: &str) -> CoreResult<String> {
    let trimmed = server_url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(CoreError::auth(
            "认证服务器地址必须以 http:// 或 https:// 开头",
        ));
    }
    let scheme_len = if trimmed.starts_with("https://") {
        8
    } else {
        7
    };
    let rest = &trimmed[scheme_len..];
    let rest_trimmed = rest.trim_end_matches('/');
    if rest_trimmed.is_empty() {
        return Err(CoreError::auth("认证服务器地址缺少主机名"));
    }
    let scheme = if scheme_len == 8 { "https" } else { "http" };
    Ok(format!("{scheme}://{rest_trimmed}"))
}

/// 提取认证服务器主机名（含端口，转小写），用作凭据仓键名的一部分。
pub fn server_host(server_url: &str) -> CoreResult<String> {
    let base = normalize_server_url(server_url)?;
    let rest = base.split_once("://").map(|(_, r)| r).unwrap_or("");
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() {
        return Err(CoreError::auth("认证服务器地址缺少主机名"));
    }
    Ok(host.to_ascii_lowercase())
}

/// 拉取认证服务器 API 根信息（metaData / skinUrls，宽容解析）。
pub async fn fetch_server_meta(
    http: &reqwest::Client,
    server_url: &str,
) -> CoreResult<AuthlibServerMeta> {
    let base = normalize_server_url(server_url)?;
    let url = format!("{base}/");
    let resp = http.get(&url).send().await.map_err(net_err)?;
    let status = resp.status();
    let text = resp.text().await.map_err(net_err)?;
    if !status.is_success() {
        return Err(CoreError::auth(format!(
            "获取认证服务器信息失败（HTTP {status}）"
        )));
    }
    serde_json::from_str(&text).map_err(|_| {
        CoreError::auth("认证服务器信息格式异常（不是有效的 authlib-injector API 根）")
    })
}

/// 用户名密码认证：`POST <server>/authserver/authenticate`。
///
/// `password` 只用于本次请求，绝不写入日志或错误信息。`clientToken`
/// 由本端随机生成（UUID v4）并随会话返回，后续 validate / refresh
/// 必须携带同一个值。
pub async fn authenticate(
    http: &reqwest::Client,
    server_url: &str,
    username: &str,
    password: &str,
) -> CoreResult<AuthlibSession> {
    let base = normalize_server_url(server_url)?;
    let host = server_host(server_url)?;
    log_authenticate_begin(username, &host);
    #[derive(Serialize)]
    struct AuthRequest<'a> {
        username: &'a str,
        password: &'a str,
        #[serde(rename = "clientToken")]
        client_token: String,
    }
    let body = AuthRequest {
        username,
        password,
        client_token: uuid::Uuid::new_v4().to_string(),
    };
    let url = format!("{base}/authserver/authenticate");
    let resp = http.post(&url).json(&body).send().await.map_err(net_err)?;
    let status = resp.status();
    let text = resp.text().await.map_err(net_err)?;
    parse_session_response(&text, status.as_u16())
}

/// 校验令牌：`POST <server>/authserver/validate`。
///
/// HTTP 204 视为有效，其它 4xx 视为失效（需要重新认证或 refresh），
/// 其余状态视为异常。
pub async fn validate(
    http: &reqwest::Client,
    server_url: &str,
    access_token: &str,
    client_token: &str,
) -> CoreResult<bool> {
    let base = normalize_server_url(server_url)?;
    let url = format!("{base}/authserver/validate");
    let body = serde_json::json!({
        "accessToken": access_token,
        "clientToken": client_token,
    });
    let resp = http.post(&url).json(&body).send().await.map_err(net_err)?;
    match resp.status().as_u16() {
        204 => Ok(true),
        s if (400..500).contains(&s) => Ok(false),
        s => Err(CoreError::auth(format!("校验令牌失败（HTTP {s}）"))),
    }
}

/// 刷新令牌：`POST <server>/authserver/refresh`，返回新会话
/// （新 accessToken；selectedProfile 可能因服务端策略缺失）。
pub async fn refresh(
    http: &reqwest::Client,
    server_url: &str,
    access_token: &str,
    client_token: &str,
) -> CoreResult<AuthlibSession> {
    let base = normalize_server_url(server_url)?;
    #[derive(Serialize)]
    struct RefreshRequest<'a> {
        #[serde(rename = "accessToken")]
        access_token: &'a str,
        #[serde(rename = "clientToken")]
        client_token: &'a str,
    }
    let body = RefreshRequest {
        access_token,
        client_token,
    };
    let url = format!("{base}/authserver/refresh");
    let resp = http.post(&url).json(&body).send().await.map_err(net_err)?;
    let status = resp.status();
    let text = resp.text().await.map_err(net_err)?;
    parse_session_response(&text, status.as_u16())
}

/// 生成 authlib-injector 的 JVM 注入参数：`-javaagent:<path>=<server>`。
///
/// `agent_path` 为 authlib-injector.jar 的本地路径，`server_url` 为
/// 认证服务器 API 根地址。
pub fn javaagent_arg(agent_path: &str, server_url: &str) -> String {
    format!("-javaagent:{agent_path}={server_url}")
}

/// 解析认证 / 刷新响应体：成功时得到会话，失败时把服务端错误转成人话。
fn parse_session_response(text: &str, status: u16) -> CoreResult<AuthlibSession> {
    let parsed: AuthlibAuthResponse = match serde_json::from_str(text) {
        Ok(p) => p,
        Err(_) => {
            return Err(CoreError::auth(format!(
                "认证服务器响应格式异常（HTTP {status}）"
            )))
        }
    };
    if let Some(message) = parsed.error_message.as_deref().filter(|m| !m.is_empty()) {
        return Err(CoreError::auth(format!("认证服务器返回错误：{message}")));
    }
    if let Some(error_name) = parsed.error.as_deref().filter(|m| !m.is_empty()) {
        let fallback = match describe_authlib_error(parsed.code.unwrap_or(status as i64)) {
            Some(message) => message,
            None => "认证服务器拒绝了本次请求",
        };
        return Err(CoreError::auth(format!("{fallback}（{error_name}）")));
    }
    if status >= 400 {
        return Err(match describe_authlib_error(status as i64) {
            Some(message) => CoreError::auth(message),
            None => CoreError::auth(format!("认证服务器返回错误（HTTP {status}）")),
        });
    }
    if parsed.access_token.is_empty() {
        return Err(CoreError::auth("认证服务器未返回访问令牌"));
    }
    Ok(AuthlibSession {
        access_token: parsed.access_token,
        client_token: parsed.client_token,
        selected_profile: parsed.selected_profile,
        available_profiles: parsed.available_profiles,
    })
}

/// 生成认证开始日志文本（脱敏点：绝不包含密码与令牌）。
fn auth_log_text(username: &str, server_host: &str) -> String {
    format!("开始 authlib-injector 认证：用户名 {username}，服务器 {server_host}（凭据不写入日志）")
}

fn log_authenticate_begin(username: &str, host: &str) {
    tracing::info!("{}", auth_log_text(username, host));
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIX_META_FULL: &str = r#"{
        "metaData": {
            "serverName": "示例认证服",
            "implementationName": "blessing-skin-server",
            "implementationVersion": "6.2.0",
            "links": {
                "homepage": "https://example.com",
                "register": "https://example.com/auth/register"
            },
            "skinDomains": [".example.com", ".minecraft.net"]
        },
        "skinUrls": ["https://skin.example.com/skins"]
    }"#;

    #[test]
    fn parse_meta_full() {
        let meta: AuthlibServerMeta = serde_json::from_str(FIX_META_FULL).unwrap();
        let md = meta.meta_data.unwrap();
        assert_eq!(md.server_name.as_deref(), Some("示例认证服"));
        assert_eq!(
            md.implementation_name.as_deref(),
            Some("blessing-skin-server")
        );
        assert_eq!(md.skin_domains, vec![".example.com", ".minecraft.net"]);
        assert_eq!(meta.skin_urls, vec!["https://skin.example.com/skins"]);
    }

    #[test]
    fn parse_meta_minimal_is_tolerant() {
        let empty: AuthlibServerMeta = serde_json::from_str("{}").unwrap();
        assert!(empty.meta_data.is_none());
        assert!(empty.skin_urls.is_empty());
        let minimal: AuthlibServerMeta =
            serde_json::from_str(r#"{"metaData":{"serverName":"仅名字"}}"#).unwrap();
        assert_eq!(
            minimal.meta_data.unwrap().server_name.as_deref(),
            Some("仅名字")
        );
    }

    #[test]
    fn session_fixture_parses() {
        let text = r#"{
            "accessToken": "token-1",
            "clientToken": "client-1",
            "availableProfiles": [
                {"id": "11111111-1111-1111-1111-111111111111", "name": "Steve"},
                {"id": "22222222-2222-2222-2222-222222222222", "name": "Alex"}
            ],
            "selectedProfile": {"id": "11111111-1111-1111-1111-111111111111", "name": "Steve"}
        }"#;
        let session = parse_session_response(text, 200).unwrap();
        assert_eq!(session.access_token, "token-1");
        assert_eq!(session.client_token, "client-1");
        assert_eq!(session.selected_profile.as_ref().unwrap().name, "Steve");
        assert_eq!(session.available_profiles.len(), 2);
        // 无 selectedProfile 时也应成功（由调用方挑角色）
        let no_selected = parse_session_response(
            r#"{"accessToken":"t2","clientToken":"c2","availableProfiles":[{"id":"i","name":"n"}]}"#,
            200,
        )
        .unwrap();
        assert!(no_selected.selected_profile.is_none());
    }

    #[test]
    fn error_response_maps_to_human_message() {
        let text = r#"{
            "error": "ForbiddenOperationException",
            "errorMessage": "Invalid credentials. Invalid username or password."
        }"#;
        let err = parse_session_response(text, 403).unwrap_err();
        assert!(err.to_string().contains("Invalid credentials"));
        // 服务器没给 errorMessage 时按状态码兜底
        let err2 =
            parse_session_response(r#"{"error":"ForbiddenOperationException"}"#, 403).unwrap_err();
        assert!(err2.to_string().contains("密码"));
        // 缺少 accessToken 视为失败
        assert!(parse_session_response(r#"{"clientToken":"c"}"#, 200).is_err());
        // 非 JSON 报文也要给出可读错误而不是 panic
        assert!(parse_session_response("<html>502</html>", 200).is_err());
    }

    #[test]
    fn server_url_helpers() {
        assert_eq!(
            normalize_server_url("https://auth.example.com/api/yggdrasil/").unwrap(),
            "https://auth.example.com/api/yggdrasil"
        );
        assert_eq!(
            server_host("HTTPS://Auth.Example.COM/api").unwrap(),
            "auth.example.com"
        );
        assert_eq!(
            server_host("http://127.0.0.1:8080/api/yggdrasil").unwrap(),
            "127.0.0.1:8080"
        );
        assert!(normalize_server_url("ftp://example.com").is_err());
        assert!(normalize_server_url("example.com").is_err());
        assert!(normalize_server_url("https://").is_err());
    }

    #[test]
    fn javaagent_param() {
        assert_eq!(
            javaagent_arg("/opt/authlib-injector.jar", "https://auth.example.com/api"),
            "-javaagent:/opt/authlib-injector.jar=https://auth.example.com/api"
        );
    }

    #[test]
    fn log_text_never_contains_password_or_token() {
        let password = "S3cret-密码-绝密-123";
        let token = "eyJhbGciOiJIUzI1NiJ9.secret.part";
        // 认证日志文本只包含用户名与服务器，不包含密码 / 令牌
        let text = auth_log_text("Steve", "auth.example.com");
        assert!(!text.contains(password));
        assert!(!text.contains(token));
        assert!(!text.contains("password"));
        assert!(text.contains("Steve"));
        assert!(text.contains("auth.example.com"));
    }
}
