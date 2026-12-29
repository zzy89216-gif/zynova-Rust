// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! authlib-injector 第三方登录（LittleSkin 等 Yggdrasil 兼容验证服务器）。
//!
//! - 服务器信息：[`fetch_server_meta`]（GET `<root>/`，解析 `meta` 元数据，
//!   并跟随 `x-authlib-injector-api-location` 响应头纠偏 API 根地址）；
//! - 账号密码登录：[`AuthlibClient::authenticate`]（POST `<root>/authserver/authenticate`）；
//! - 令牌续期 / 校验：[`AuthlibClient::refresh`] / [`AuthlibClient::validate`]；
//! - 启动注入参数：[`AuthlibInjectArgs`]（`-javaagent:<authlib-injector.jar>=<server>`
//!   与 `--accessToken` / `--username` / `--uuid`）。
//!
//! 访问令牌由调用方经 [`crate::manager::authlib_access_key`] 存入凭据仓，
//! 本模块只经手参数与返回值，绝不打印令牌。

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use zynova_config::SecretsStore;
use zynova_core::{CoreError, CoreResult};
use zynova_storage::AccountRow;

use crate::error_codes;
use crate::impl_redacted_debug;
use crate::manager::{authlib_access_key, uuid_undashed, AccountExtra, TokenRefresh, KIND_AUTHLIB};

// ---------- 数据模型 ----------

/// Yggdrasil 角色档案（`selectedProfile` / `availableProfiles` 的元素）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct YggProfile {
    /// 角色 UUID（多数服务器为带连字符形式）。
    pub id: String,
    /// 角色名。
    pub name: String,
}

/// authenticate / refresh 的响应。
#[derive(Clone, Deserialize)]
pub struct AuthResult {
    /// 访问令牌（敏感）。
    #[serde(rename = "accessToken")]
    pub access_token: String,
    /// 服务器回显的 clientToken（续期时需保持一致）。
    #[serde(rename = "clientToken", default)]
    pub client_token: String,
    /// 服务器自动选中的角色（单角色账号）。
    #[serde(rename = "selectedProfile")]
    pub selected_profile: Option<YggProfile>,
    /// 可选角色列表（多角色账号）。
    #[serde(rename = "availableProfiles", default)]
    pub available_profiles: Vec<YggProfile>,
    /// 用户信息（可选）。
    #[serde(rename = "user")]
    pub user: Option<YggUser>,
}

impl_redacted_debug!(AuthResult {
    show: [client_token, selected_profile, available_profiles, user],
    hide: [access_token],
});

/// Yggdrasil 用户信息。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct YggUser {
    /// 用户 ID。
    pub id: String,
}

/// 服务器元数据。
#[derive(Clone, Debug)]
pub struct ServerMeta {
    /// 服务器 API 根地址（已归一化，以 `/` 结尾）。
    pub root_url: String,
    /// 服务器名称。
    pub server_name: String,
    /// 皮肤域名白名单。
    pub skin_domains: Vec<String>,
    /// 注册页地址（可选）。
    pub register_url: Option<String>,
}

/// authlib-injector 启动注入参数。
///
/// `uuid` 为去掉连字符的形式（与启动参数 `auth_uuid` / `--uuid` 的惯例一致）。
#[derive(Clone)]
pub struct AuthlibInjectArgs {
    /// `-javaagent:<jar>=<server>` 参数。
    pub javaagent: String,
    /// `--accessToken` 的值（敏感）。
    pub access_token: String,
    /// `--username` 的值。
    pub username: String,
    /// `--uuid` 的值（无连字符）。
    pub uuid: String,
}

impl AuthlibInjectArgs {
    /// 构建注入参数。
    ///
    /// - `jar_path`：authlib-injector.jar 的本地路径；
    /// - `server_root`：验证服务器根地址（自动归一化）；
    /// - `uuid` / `access_token`：接受任意常见格式（自动去连字符）。
    pub fn new(
        jar_path: impl AsRef<std::path::Path>,
        server_root: &str,
        username: &str,
        uuid: &str,
        access_token: &str,
    ) -> Self {
        Self {
            javaagent: format!(
                "-javaagent:{}={}",
                jar_path.as_ref().display(),
                normalize_server_root(server_root)
            ),
            access_token: access_token.to_string(),
            username: username.to_string(),
            uuid: uuid_undashed(&uuid.to_lowercase()),
        }
    }

    /// 生成启动参数列表：javaagent 在前，令牌与身份参数紧随其后。
    pub fn to_args(&self) -> Vec<String> {
        vec![
            self.javaagent.clone(),
            "--accessToken".to_string(),
            self.access_token.clone(),
            "--username".to_string(),
            self.username.clone(),
            "--uuid".to_string(),
            self.uuid.clone(),
        ]
    }
}

impl_redacted_debug!(AuthlibInjectArgs {
    show: [javaagent, username, uuid],
    hide: [access_token],
});

// ---------- 请求体模型（私有） ----------

#[derive(Serialize)]
struct AuthRequest<'a> {
    agent: Agent,
    username: &'a str,
    password: &'a str,
    #[serde(rename = "clientToken")]
    client_token: &'a str,
    #[serde(rename = "requestUser")]
    request_user: bool,
}

#[derive(Serialize)]
struct Agent {
    name: &'static str,
    version: u8,
}

#[derive(Serialize)]
struct TokenRequest {
    #[serde(rename = "accessToken")]
    access_token: String,
    #[serde(rename = "clientToken")]
    client_token: String,
    #[serde(rename = "selectedProfile", skip_serializing_if = "Option::is_none")]
    selected_profile: Option<YggProfile>,
}

// ---------- 验证客户端 ----------

/// authlib-injector 验证客户端。
#[derive(Clone, Debug)]
pub struct AuthlibClient {
    http: reqwest::Client,
    /// API 根地址（以 `/` 结尾）。
    root: String,
    client_token: String,
}

impl AuthlibClient {
    /// 创建客户端；`root` 会被 [`normalize_server_root`] 归一化。
    pub fn new(
        http: reqwest::Client,
        root: impl Into<String>,
        client_token: impl Into<String>,
    ) -> Self {
        Self {
            http,
            root: normalize_server_root(&root.into()),
            client_token: client_token.into(),
        }
    }

    /// 服务器 API 根地址。
    pub fn root(&self) -> &str {
        &self.root
    }

    /// 账号密码登录（Yggdrasil `authenticate`）。
    pub async fn authenticate(&self, username: &str, password: &str) -> CoreResult<AuthResult> {
        let body = AuthRequest {
            agent: Agent {
                name: "Minecraft",
                version: 1,
            },
            username,
            password,
            client_token: &self.client_token,
            request_user: true,
        };
        let (status, text) = self.post("/authserver/authenticate", &body).await?;
        parse_auth_result(status, &text)
    }

    /// 刷新访问令牌（Yggdrasil `refresh`）；`select` 用于多角色账号重新指定角色。
    pub async fn refresh(
        &self,
        access_token: &str,
        select: Option<&YggProfile>,
    ) -> CoreResult<AuthResult> {
        let body = TokenRequest {
            access_token: access_token.to_string(),
            client_token: self.client_token.clone(),
            selected_profile: select.cloned(),
        };
        let (status, text) = self.post("/authserver/refresh", &body).await?;
        parse_auth_result(status, &text)
    }

    /// 校验访问令牌是否仍被服务器接受（Yggdrasil `validate`）。
    ///
    /// 返回 `Ok(true)` 表示有效，`Ok(false)` 表示已被拒绝（HTTP 403）。
    pub async fn validate(&self, access_token: &str) -> CoreResult<bool> {
        let body = TokenRequest {
            access_token: access_token.to_string(),
            client_token: self.client_token.clone(),
            selected_profile: None,
        };
        let (status, text) = self.post("/authserver/validate", &body).await?;
        if (200..300).contains(&status) {
            Ok(true)
        } else if status == 403 {
            Ok(false)
        } else {
            Err(parse_auth_error(status, &text))
        }
    }

    async fn post<T: Serialize>(&self, path: &str, body: &T) -> CoreResult<(u16, String)> {
        let resp = self
            .http
            .post(format!("{}{}", self.root, path))
            .json(body)
            .send()
            .await?;
        let status = resp.status().as_u16();
        let text = resp.text().await?;
        Ok((status, text))
    }
}

/// 获取 authlib-injector 服务器元数据。
///
/// 自动补齐地址格式，并跟随一次 `x-authlib-injector-api-location` 响应头
/// 纠偏 API 根地址（与 HMCL / Zalith 行为一致）。
pub async fn fetch_server_meta(http: &reqwest::Client, base_url: &str) -> CoreResult<ServerMeta> {
    if base_url.trim().is_empty() {
        return Err(CoreError::auth("验证服务器地址不能为空"));
    }
    let mut root = normalize_server_root(base_url);
    let mut resp = http.get(&root).send().await?;
    if let Some(location) = resp
        .headers()
        .get("x-authlib-injector-api-location")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string())
    {
        let candidate = normalize_server_root(&join_url(&root, &location));
        if candidate != root {
            root = candidate;
            resp = http.get(&root).send().await?;
        }
    }
    let status = resp.status().as_u16();
    let body = resp.text().await?;
    parse_server_meta(&root, status, &body)
}

// ---------- 响应解析（纯函数，便于单元测试） ----------

/// 解析服务器元数据响应。
pub fn parse_server_meta(root: &str, status: u16, body: &str) -> CoreResult<ServerMeta> {
    if !(200..300).contains(&status) {
        return Err(CoreError::auth(format!(
            "获取验证服务器信息失败（HTTP {status}）{}",
            error_codes::message_suffix(error_codes::extract_server_message(body).as_deref())
        )));
    }
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| CoreError::auth(format!("验证服务器响应不是有效 JSON：{e}")))?;
    let meta = value.get("meta").ok_or_else(|| {
        CoreError::auth("验证服务器响应缺少 meta 字段，可能不是 authlib-injector 服务器")
    })?;
    let server_name = meta
        .get("serverName")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let skin_domains = meta
        .get("skinDomains")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let register_url = meta
        .get("links")
        .and_then(|links| links.get("register"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok(ServerMeta {
        root_url: root.to_string(),
        server_name,
        skin_domains,
        register_url,
    })
}

/// 解析 authenticate / refresh 响应。
pub fn parse_auth_result(status: u16, body: &str) -> CoreResult<AuthResult> {
    if (200..300).contains(&status) {
        return serde_json::from_str(body)
            .map_err(|e| CoreError::auth(format!("验证服务器响应解析失败：{e}")));
    }
    Err(parse_auth_error(status, body))
}

/// 把验证服务器的错误响应转换为 [`CoreError`]。
///
/// 只提取服务器给出的用户可读消息（errorMessage / message），
/// 绝不把原始响应体（可能含令牌回显）放进错误信息。
pub fn parse_auth_error(status: u16, body: &str) -> CoreError {
    let server_message = error_codes::extract_server_message(body);
    CoreError::auth(error_codes::authlib_error_message(
        status,
        server_message.as_deref(),
    ))
}

// ---------- 地址处理 ----------

/// 归一化服务器根地址：
/// - 缺省补 `https://`；
/// - scheme 与主机名转小写（路径保持原样，避免改坏带大小写的 API 路径）；
/// - 保证以 `/` 结尾。
pub fn normalize_server_root(url: &str) -> String {
    let trimmed = url.trim();
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let lowered = lowercase_scheme_host(&with_scheme);
    match lowered.strip_suffix('/') {
        Some(stripped) => format!("{stripped}/"),
        None => format!("{lowered}/"),
    }
}

/// 只把 scheme 与主机名转小写；路径 / 查询原样保留。
fn lowercase_scheme_host(url: &str) -> String {
    match url.find("://") {
        None => url.to_string(),
        Some(idx) => {
            let rest = &url[idx + 3..];
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            format!(
                "{}://{}{}",
                url[..idx].to_ascii_lowercase(),
                rest[..end].to_ascii_lowercase(),
                &rest[end..]
            )
        }
    }
}

/// 以服务器根地址为基准拼接相对地址（用于 `x-authlib-injector-api-location`）。
fn join_url(base: &str, relative: &str) -> String {
    if relative.starts_with("http://") || relative.starts_with("https://") {
        relative.to_string()
    } else if relative.starts_with('/') {
        // 根相对：拼到主机名后
        match base.find("://") {
            Some(idx) => {
                let after_scheme = &base[idx + 3..];
                let host_end = after_scheme
                    .find('/')
                    .map(|offset| idx + 3 + offset)
                    .unwrap_or(base.len());
                format!("{}{}", &base[..host_end], relative)
            }
            None => relative.to_string(),
        }
    } else {
        format!("{base}{relative}")
    }
}

// ---------- 令牌刷新器 ----------

/// 外置账号令牌刷新器：先校验令牌，失效则用 `/authserver/refresh` 续期。
#[derive(Clone, Debug)]
pub struct AuthlibTokenRefresher {
    http: reqwest::Client,
}

impl AuthlibTokenRefresher {
    /// 创建刷新器。
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }
}

#[async_trait]
impl TokenRefresh for AuthlibTokenRefresher {
    fn kind(&self) -> &'static str {
        KIND_AUTHLIB
    }

    fn needs_refresh(&self, account: &AccountRow, now_millis: i64) -> bool {
        // authlib 令牌没有固定过期时间：只有 extra 里显式记录了过期时间且已过才刷新
        let extra = AccountExtra::parse(&account.extra);
        extra
            .expires_at
            .map(|expires_at| expires_at <= now_millis)
            .unwrap_or(false)
    }

    async fn refresh(
        &self,
        account: &AccountRow,
        secrets: &SecretsStore,
    ) -> CoreResult<Option<i64>> {
        let extra = AccountExtra::parse(&account.extra);
        let server_root = extra
            .authlib_server
            .clone()
            .ok_or_else(|| CoreError::auth("缺少外置验证服务器地址，无法刷新"))?;
        let access_token = secrets
            .get(&authlib_access_key(&account.uuid))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| CoreError::auth("缺少外置账号访问令牌，请重新登录该账号"))?;
        let client_token = extra
            .client_token
            .filter(|token| !token.is_empty())
            .unwrap_or_default();
        let client = AuthlibClient::new(self.http.clone(), server_root, client_token);
        if client.validate(&access_token).await? {
            return Ok(extra.expires_at);
        }
        let profile = YggProfile {
            id: account.uuid.clone(),
            name: account.username.clone(),
        };
        let result = client.refresh(&access_token, Some(&profile)).await?;
        secrets.set(
            authlib_access_key(&account.uuid),
            result.access_token.clone(),
        )?;
        Ok(extra.expires_at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const META_JSON: &str = r#"{
        "meta": {
            "serverName": "LittleSkin",
            "implementationName": "authlib-injector",
            "implementationVersion": "1.2.3",
            "links": { "register": "https://littleskin.cn/auth/register" },
            "skinDomains": ["littleskin.cn", "*.littleskin.cn"]
        }
    }"#;

    const AUTH_SINGLE_JSON: &str = r#"{
        "accessToken": "FAKE-AUTHLIB-ACCESS",
        "clientToken": "FAKE-CLIENT-TOKEN",
        "selectedProfile": { "id": "a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b", "name": "Steve" },
        "availableProfiles": [
            { "id": "a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b", "name": "Steve" }
        ],
        "user": { "id": "0123456789abcdef0123456789abcdef" }
    }"#;

    const AUTH_MULTI_JSON: &str = r#"{
        "accessToken": "FAKE-AUTHLIB-ACCESS",
        "clientToken": "FAKE-CLIENT-TOKEN",
        "availableProfiles": [
            { "id": "11111111-2222-3333-4444-555555555555", "name": "Alex" },
            { "id": "66666666-7777-8888-9999-000000000000", "name": "Steve" }
        ]
    }"#;

    #[test]
    fn normalize_server_root_cases() {
        assert_eq!(
            normalize_server_root("littleskin.cn/api/yggdrasil"),
            "https://littleskin.cn/api/yggdrasil/"
        );
        // 只小写 scheme 与主机名，路径保持原样
        assert_eq!(
            normalize_server_root("HTTPS://WWW.Example.COM/api/Yggdrasil"),
            "https://www.example.com/api/Yggdrasil/"
        );
        assert_eq!(
            normalize_server_root("https://littleskin.cn/api/yggdrasil/"),
            "https://littleskin.cn/api/yggdrasil/"
        );
        assert_eq!(
            normalize_server_root(" http://local.test:8080/yggdrasil "),
            "http://local.test:8080/yggdrasil/"
        );
    }

    #[test]
    fn parse_meta_fixture() {
        let root = "https://littleskin.cn/api/yggdrasil/";
        let meta = parse_server_meta(root, 200, META_JSON).unwrap();
        assert_eq!(meta.server_name, "LittleSkin");
        assert_eq!(
            meta.skin_domains,
            vec!["littleskin.cn".to_string(), "*.littleskin.cn".to_string()]
        );
        assert_eq!(
            meta.register_url.as_deref(),
            Some("https://littleskin.cn/auth/register")
        );
        assert_eq!(meta.root_url, root);

        assert!(parse_server_meta("https://x/", 200, r#"{"no":"meta"}"#).is_err());
        assert!(parse_server_meta("https://x/", 500, "{}").is_err());
    }

    #[test]
    fn parse_auth_results() {
        let single = parse_auth_result(200, AUTH_SINGLE_JSON).unwrap();
        assert_eq!(single.access_token, "FAKE-AUTHLIB-ACCESS");
        assert_eq!(single.client_token, "FAKE-CLIENT-TOKEN");
        assert_eq!(
            single.selected_profile.as_ref().map(|p| p.name.as_str()),
            Some("Steve")
        );
        assert_eq!(
            single.user.as_ref().map(|u| u.id.as_str()),
            Some("0123456789abcdef0123456789abcdef")
        );

        let multi = parse_auth_result(200, AUTH_MULTI_JSON).unwrap();
        assert!(multi.selected_profile.is_none());
        assert_eq!(multi.available_profiles.len(), 2);

        assert!(parse_auth_result(403, AUTH_SINGLE_JSON).is_err());
    }

    #[test]
    fn auth_error_hides_unknown_body_fields() {
        let body = r#"{"errorMessage":"密码错误","secretToken":"FAKE-AUTHLIB-TOKEN-LEAK"}"#;
        let text = parse_auth_error(400, body).to_string();
        assert!(text.contains("密码错误"));
        assert!(!text.contains("FAKE-AUTHLIB-TOKEN-LEAK"));
    }

    #[test]
    fn inject_args_and_debug() {
        let args = AuthlibInjectArgs::new(
            "/plugins/authlib-injector.jar",
            "littleskin.cn/api/yggdrasil",
            "Steve",
            "A1B2C3D4-E5F6-0172-8A9B-0C1D2E3F4A5B",
            "SECRET-ACCESS",
        );
        let list = args.to_args();
        assert_eq!(
            list[0],
            "-javaagent:/plugins/authlib-injector.jar=https://littleskin.cn/api/yggdrasil/"
        );
        assert_eq!(list[1], "--accessToken");
        assert_eq!(list[2], "SECRET-ACCESS");
        assert_eq!(list[3], "--username");
        assert_eq!(list[4], "Steve");
        assert_eq!(list[5], "--uuid");
        assert_eq!(list[6], "a1b2c3d4e5f601728a9b0c1d2e3f4a5b");
        assert_eq!(args.uuid, "a1b2c3d4e5f601728a9b0c1d2e3f4a5b");
        let debug = format!("{args:?}");
        assert!(!debug.contains("SECRET-ACCESS"));

        let result = parse_auth_result(200, AUTH_SINGLE_JSON).unwrap();
        assert!(!format!("{result:?}").contains("FAKE-AUTHLIB-ACCESS"));
    }

    #[test]
    fn join_url_cases() {
        assert_eq!(
            join_url("https://x.cn/api/yggdrasil/", "/api/yggdrasil"),
            "https://x.cn/api/yggdrasil"
        );
        assert_eq!(join_url("https://x.cn/a/", "b"), "https://x.cn/a/b");
        assert_eq!(
            join_url("https://x.cn/a/", "https://y.cn/"),
            "https://y.cn/"
        );
    }

    #[test]
    fn client_normalizes_root() {
        let client =
            AuthlibClient::new(reqwest::Client::new(), "littleskin.cn/api/yggdrasil", "ct");
        assert_eq!(client.root(), "https://littleskin.cn/api/yggdrasil/");
    }
}
