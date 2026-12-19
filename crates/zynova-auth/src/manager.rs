//! 账号管理：增删查、当前账号选择与启动档案。
//!
//! 存储分工：
//! - [`zynova_storage::Database`]：账号行（id / kind / username / uuid / extra），
//!   extra 只放非敏感 JSON（服务器地址、皮肤 URL、令牌过期毫秒时间戳）；
//! - [`zynova_config::SecretsStore`]：全部令牌，键名约定见
//!   [`ms_access_key`] / [`ms_refresh_key`] / [`authlib_access_key`] /
//!   [`authlib_client_key`]。
//!
//! 同步方法只碰本地存储；带网络的方法（`refresh_microsoft` / `add_authlib` /
//! `validate_authlib` / `refresh_authlib`）是 `async`。

use std::fmt;
use std::sync::Arc;

use serde::Serialize;
use zynova_config::SecretsStore;
use zynova_core::{now_millis, CoreError, CoreResult};
use zynova_storage::{AccountRow, Database};

use crate::authlib;
use crate::microsoft::{MicrosoftAuth, MicrosoftSession};
use crate::offline;

/// 账号种类（`AccountRow.kind`）：离线账号。
pub const KIND_OFFLINE: &str = "offline";
/// 账号种类（`AccountRow.kind`）：Microsoft 账号。
pub const KIND_MICROSOFT: &str = "microsoft";
/// 账号种类（`AccountRow.kind`）：authlib-injector 外置账号。
pub const KIND_AUTHLIB: &str = "authlib";

/// “当前账号”在 kv 表中的键名。
const KV_CURRENT: &str = "auth.current";
/// 离线账号的占位访问令牌（Minecraft 启动惯例用 "0"）。
const OFFLINE_DUMMY_TOKEN: &str = "0";
/// 启动参数 userType：离线账号用 legacy。
const USER_TYPE_LEGACY: &str = "legacy";
/// 启动参数 userType：Microsoft 与 authlib 外置账号都按 msa 传。
const USER_TYPE_MSA: &str = "msa";
/// 令牌过期前提前视为到期的余量（毫秒），避免启动中途失效。
const TOKEN_EXPIRY_MARGIN_MILLIS: i64 = 60_000;

/// extra JSON 键：令牌过期时间（Unix 毫秒，非敏感）。
const EXTRA_EXPIRES_AT: &str = "token_expires_at_millis";
/// extra JSON 键：认证服务器地址（非敏感）。
const EXTRA_SERVER_URL: &str = "server_url";
/// extra JSON 键：皮肤 URL（非敏感）。
const EXTRA_SKIN_URL: &str = "skin_url";

/// Microsoft 账号访问令牌在凭据仓中的键名（`ms:<uuid>:access`）。
pub fn ms_access_key(uuid: &str) -> String {
    format!("ms:{uuid}:access")
}

/// Microsoft 账号刷新令牌在凭据仓中的键名（`ms:<uuid>:refresh`）。
pub fn ms_refresh_key(uuid: &str) -> String {
    format!("ms:{uuid}:refresh")
}

/// authlib 账号访问令牌在凭据仓中的键名（`authlib:<host>:<uuid>:access`）。
pub fn authlib_access_key(server_host: &str, uuid: &str) -> String {
    format!("authlib:{server_host}:{uuid}:access")
}

/// authlib 账号 client token 在凭据仓中的键名
/// （`authlib:<host>:<uuid>:client`，validate / refresh 时使用）。
pub fn authlib_client_key(server_host: &str, uuid: &str) -> String {
    format!("authlib:{server_host}:{uuid}:client")
}

/// 账号列表项（不含任何敏感信息）。
#[derive(Debug, Clone, Serialize)]
pub struct AccountInfo {
    /// 账号 ID。
    pub id: String,
    /// 账号种类：offline / microsoft / authlib。
    pub kind: String,
    /// 用户名（离线为玩家名，MS / authlib 为档案名）。
    pub username: String,
    /// 玩家 UUID 字符串。
    pub uuid: String,
    /// 是否为当前选中账号。
    pub is_current: bool,
}

/// 启动一个实例所需的账号档案。
#[derive(Clone, Serialize)]
pub struct LaunchProfile {
    /// 启动参数 `--username`。
    pub username: String,
    /// 启动参数 `--uuid`（带连字符的标准形式）。
    pub uuid: String,
    /// 启动参数 `--accessToken`（离线账号为 "0"；其余为真实令牌）。
    pub access_token: String,
    /// 启动参数 userType：legacy（离线）/ msa（Microsoft 与 authlib）。
    pub user_type: String,
}

impl fmt::Debug for LaunchProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 手写 Debug：access_token 属于敏感信息，任何调试输出都必须脱敏。
        f.debug_struct("LaunchProfile")
            .field("username", &self.username)
            .field("uuid", &self.uuid)
            .field("access_token", &"<已脱敏>")
            .field("user_type", &self.user_type)
            .finish()
    }
}

/// 账号管理器。数据库只存非敏感字段，令牌存于凭据仓。
pub struct AccountManager {
    db: Arc<Database>,
    secrets: Arc<SecretsStore>,
}

impl AccountManager {
    /// 创建管理器。
    pub fn new(db: Arc<Database>, secrets: Arc<SecretsStore>) -> Self {
        Self { db, secrets }
    }

    /// 添加离线账号。同名重复添加会得到同一玩家 UUID，但账号 ID 不同。
    pub fn add_offline(&self, name: &str) -> CoreResult<AccountInfo> {
        let profile = offline::create_profile(name)?;
        let row = AccountRow {
            id: profile.id.clone(),
            kind: KIND_OFFLINE.to_string(),
            username: profile.name.clone(),
            uuid: profile.uuid.to_string(),
            extra: "{}".to_string(),
        };
        self.db.upsert_account(&row, now_millis())?;
        tracing::info!("已添加离线账号 {}", row.username);
        Ok(AccountInfo {
            id: row.id,
            kind: row.kind,
            username: row.username,
            uuid: row.uuid,
            is_current: false,
        })
    }

    /// 保存一次 Microsoft 登录 / 刷新结果：写账号行与凭据，返回账号 ID。
    ///
    /// 账号 ID 取玩家档案 UUID，因此同一 Microsoft 账号重复保存是幂等的。
    pub fn save_microsoft_session(&self, session: &MicrosoftSession) -> CoreResult<String> {
        let skin_url = session
            .profile
            .skins
            .iter()
            .find(|skin| skin.state == "ACTIVE")
            .or_else(|| session.profile.skins.first())
            .map(|skin| skin.url.clone())
            .unwrap_or_default();
        let mut extra = serde_json::Map::new();
        extra.insert(
            EXTRA_EXPIRES_AT.to_string(),
            serde_json::Value::from(session.expires_at_millis),
        );
        extra.insert(
            EXTRA_SKIN_URL.to_string(),
            serde_json::Value::from(skin_url),
        );
        let row = AccountRow {
            id: session.profile.id.clone(),
            kind: KIND_MICROSOFT.to_string(),
            username: session.profile.name.clone(),
            uuid: session.profile.id.clone(),
            extra: serde_json::Value::Object(extra).to_string(),
        };
        self.db.upsert_account(&row, now_millis())?;
        self.secrets.set(
            ms_access_key(row.uuid.as_str()).as_str(),
            session.access_token.as_str(),
        )?;
        if let Some(refresh_token) = session.refresh_token.as_deref() {
            if !refresh_token.is_empty() {
                self.secrets
                    .set(ms_refresh_key(row.uuid.as_str()).as_str(), refresh_token)?;
            }
        }
        Ok(row.id)
    }

    /// 添加 authlib-injector 账号：用户名密码认证并保存（联网）。
    ///
    /// 有 `selectedProfile` 时优先使用，否则取第一个可用角色。
    pub async fn add_authlib(
        &self,
        http: &reqwest::Client,
        server_url: &str,
        username: &str,
        password: &str,
    ) -> CoreResult<AccountInfo> {
        let session = authlib::authenticate(http, server_url, username, password).await?;
        let profile = session
            .selected_profile
            .clone()
            .or_else(|| session.available_profiles.first().cloned())
            .ok_or_else(|| CoreError::auth("该账号在认证服务器上没有可用角色"))?;
        let host = authlib::server_host(server_url)?;
        let id = format!("authlib-{host}-{}", profile.id);
        let mut extra = serde_json::Map::new();
        extra.insert(
            EXTRA_SERVER_URL.to_string(),
            serde_json::Value::from(authlib::normalize_server_url(server_url)?),
        );
        let row = AccountRow {
            id: id.clone(),
            kind: KIND_AUTHLIB.to_string(),
            username: profile.name.clone(),
            uuid: profile.id.clone(),
            extra: serde_json::Value::Object(extra).to_string(),
        };
        self.db.upsert_account(&row, now_millis())?;
        let access_key = authlib_access_key(host.as_str(), profile.id.as_str());
        let client_key = authlib_client_key(host.as_str(), profile.id.as_str());
        self.secrets
            .set(access_key.as_str(), session.access_token.as_str())?;
        self.secrets
            .set(client_key.as_str(), session.client_token.as_str())?;
        tracing::info!("已添加 authlib 账号：服务器 {host}");
        Ok(AccountInfo {
            id,
            kind: KIND_AUTHLIB.to_string(),
            username: profile.name,
            uuid: profile.id,
            is_current: false,
        })
    }

    /// 列出全部账号（按用户名排序，与数据库一致）。
    pub fn list(&self) -> CoreResult<Vec<AccountInfo>> {
        let current = self.db.kv_get(KV_CURRENT)?;
        Ok(self
            .db
            .list_accounts()?
            .into_iter()
            .map(|row| AccountInfo {
                is_current: current.as_deref() == Some(row.id.as_str()),
                id: row.id,
                kind: row.kind,
                username: row.username,
                uuid: row.uuid,
            })
            .collect())
    }

    /// 删除账号（同时清理其凭据）；若删除的是当前账号则清空当前选择。
    /// 账号不存在时报错。
    pub fn remove(&self, id: &str) -> CoreResult<()> {
        let row = self.find_row(id)?;
        self.db.delete_account(id)?;
        // 凭据清理失败不阻断删除（账号行已删，残留凭据无入口）。
        let _ = self.secrets.remove(ms_access_key(&row.uuid).as_str());
        let _ = self.secrets.remove(ms_refresh_key(&row.uuid).as_str());
        if let Some(server_url) = extra_string(&row.extra, EXTRA_SERVER_URL) {
            if let Ok(host) = authlib::server_host(&server_url) {
                let _ = self
                    .secrets
                    .remove(authlib_access_key(host.as_str(), &row.uuid).as_str());
                let _ = self
                    .secrets
                    .remove(authlib_client_key(host.as_str(), &row.uuid).as_str());
            }
        }
        if self.db.kv_get(KV_CURRENT)?.as_deref() == Some(id) {
            self.db.kv_delete(KV_CURRENT)?;
        }
        tracing::info!("已删除账号 {id}");
        Ok(())
    }

    /// 设置当前使用的账号（需已存在）。
    pub fn set_current(&self, id: &str) -> CoreResult<()> {
        self.find_row(id)?;
        self.db.kv_set(KV_CURRENT, id)
    }

    /// 当前账号 ID（未设置或账号已删除时为 None）。
    pub fn current(&self) -> CoreResult<Option<String>> {
        match self.db.kv_get(KV_CURRENT)? {
            Some(id) => match self.find_row(&id) {
                Ok(_) => Ok(Some(id)),
                // 指向的账号已不存在，视为未选择。
                Err(_) => Ok(None),
            },
            None => Ok(None),
        }
    }

    /// 取启动一个实例所需的账号档案。
    ///
    /// - offline：access_token 为 "0"，user_type 为 legacy；
    /// - microsoft / authlib：从凭据仓读取令牌；令牌缺失或已过期时
    ///   返回明确错误（提示重新登录或刷新）。
    pub fn launch_profile(&self, id: &str) -> CoreResult<LaunchProfile> {
        let row = self.find_row(id)?;
        match row.kind.as_str() {
            KIND_OFFLINE => Ok(LaunchProfile {
                username: row.username,
                uuid: row.uuid,
                access_token: OFFLINE_DUMMY_TOKEN.to_string(),
                user_type: USER_TYPE_LEGACY.to_string(),
            }),
            KIND_MICROSOFT => {
                let access_token = self.require_secret(
                    ms_access_key(&row.uuid).as_str(),
                    "Microsoft 访问令牌缺失，请重新登录该账号",
                )?;
                self.check_expiry(&row, "Microsoft")?;
                Ok(LaunchProfile {
                    username: row.username,
                    uuid: row.uuid,
                    access_token,
                    user_type: USER_TYPE_MSA.to_string(),
                })
            }
            KIND_AUTHLIB => {
                let server_url = extra_string(&row.extra, EXTRA_SERVER_URL)
                    .ok_or_else(|| CoreError::auth("账号缺少认证服务器信息，请重新登录"))?;
                let host = authlib::server_host(&server_url)?;
                let access_token = self.require_secret(
                    authlib_access_key(host.as_str(), &row.uuid).as_str(),
                    "authlib 访问令牌缺失，请重新登录该账号",
                )?;
                self.check_expiry(&row, "authlib")?;
                Ok(LaunchProfile {
                    username: row.username,
                    uuid: row.uuid,
                    access_token,
                    user_type: USER_TYPE_MSA.to_string(),
                })
            }
            other => Err(CoreError::auth(format!("未知账号类型: {other}"))),
        }
    }

    /// 刷新 Microsoft 账号令牌（联网）：refresh_token 换新令牌后重新走
    /// XBL / XSTS / MC 流程，更新凭据与过期时间，返回最新启动档案。
    /// `client_id` 为空会报设置错误。
    pub async fn refresh_microsoft(
        &self,
        id: &str,
        client_id: &str,
        http: &reqwest::Client,
    ) -> CoreResult<LaunchProfile> {
        let row = self.find_row(id)?;
        if row.kind != KIND_MICROSOFT {
            return Err(CoreError::auth("只有 Microsoft 账号支持这个刷新入口"));
        }
        let refresh_token = self
            .secrets
            .get(ms_refresh_key(&row.uuid).as_str())
            .ok_or_else(|| CoreError::auth("没有可用的刷新令牌，请重新登录该账号"))?;
        let auth = MicrosoftAuth::new(http, client_id)?;
        let token = auth.refresh_token(refresh_token.as_str()).await?;
        let session = auth.exchange(&token).await?;
        let new_id = self.save_microsoft_session(&session)?;
        // 档案 id 理论上不变；万一变化则把当前选择跟着迁移。
        if new_id != row.id && self.current()?.as_deref() == Some(row.id.as_str()) {
            self.set_current(&new_id)?;
        }
        self.launch_profile(&new_id)
    }

    /// 校验 authlib 账号令牌是否仍然有效（联网）。
    pub async fn validate_authlib(&self, id: &str, http: &reqwest::Client) -> CoreResult<bool> {
        let (server_url, _host, _uuid, access, client) = self.authlib_context(id)?;
        authlib::validate(http, &server_url, &access, &client).await
    }

    /// 刷新 authlib 账号令牌（联网），并更新凭据仓。
    pub async fn refresh_authlib(&self, id: &str, http: &reqwest::Client) -> CoreResult<()> {
        let (server_url, host, uuid, access, client) = self.authlib_context(id)?;
        let session = authlib::refresh(http, &server_url, &access, &client).await?;
        self.secrets.set(
            authlib_access_key(host.as_str(), &uuid).as_str(),
            session.access_token.as_str(),
        )?;
        if !session.client_token.is_empty() {
            self.secrets.set(
                authlib_client_key(host.as_str(), &uuid).as_str(),
                session.client_token.as_str(),
            )?;
        }
        Ok(())
    }

    /// 读取 authlib 账号做联网操作所需的全部上下文。
    fn authlib_context(&self, id: &str) -> CoreResult<(String, String, String, String, String)> {
        let row = self.find_row(id)?;
        if row.kind != KIND_AUTHLIB {
            return Err(CoreError::auth("只有 authlib 账号支持此操作"));
        }
        let server_url = extra_string(&row.extra, EXTRA_SERVER_URL)
            .ok_or_else(|| CoreError::auth("账号缺少认证服务器信息，请重新登录"))?;
        let host = authlib::server_host(&server_url)?;
        let access = self.require_secret(
            authlib_access_key(host.as_str(), &row.uuid).as_str(),
            "authlib 访问令牌缺失，请重新登录",
        )?;
        let client = self.require_secret(
            authlib_client_key(host.as_str(), &row.uuid).as_str(),
            "authlib client token 缺失，请重新登录",
        )?;
        Ok((server_url, host, row.uuid, access, client))
    }

    /// 按 ID 找账号行，不存在时报错。
    fn find_row(&self, id: &str) -> CoreResult<AccountRow> {
        self.db
            .list_accounts()?
            .into_iter()
            .find(|row| row.id == id)
            .ok_or_else(|| CoreError::auth(format!("账号不存在: {id}")))
    }

    /// 读取凭据，缺失时报出明确错误。
    fn require_secret(&self, key: &str, missing_message: &str) -> CoreResult<String> {
        self.secrets
            .get(key)
            .ok_or_else(|| CoreError::auth(missing_message))
    }

    /// 令牌过期检查（extra 里没有过期时间则跳过）。
    fn check_expiry(&self, row: &AccountRow, label: &str) -> CoreResult<()> {
        if let Some(expires_at) = extra_i64(&row.extra, EXTRA_EXPIRES_AT) {
            if now_millis() >= expires_at - TOKEN_EXPIRY_MARGIN_MILLIS {
                return Err(CoreError::auth(format!(
                    "{label} 令牌已过期，请先刷新该账号"
                )));
            }
        }
        Ok(())
    }
}

/// 解析 extra JSON（损坏时按空对象处理）。
fn extra_value(extra: &str) -> serde_json::Value {
    serde_json::from_str(extra).unwrap_or(serde_json::Value::Null)
}

/// 读取 extra JSON 里的字符串字段。
fn extra_string(extra: &str, key: &str) -> Option<String> {
    extra_value(extra)
        .get(key)
        .and_then(|value| value.as_str())
        .map(|value| value.to_string())
}

/// 读取 extra JSON 里的整数字段。
fn extra_i64(extra: &str, key: &str) -> Option<i64> {
    extra_value(extra).get(key).and_then(|value| value.as_i64())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::microsoft::{McProfile, McSkin, MicrosoftSession};
    use crate::offline::offline_uuid;

    use super::*;

    static TMP_SEQ: AtomicU32 = AtomicU32::new(0);

    /// 临时凭据文件（每个测试独立目录，结束后整体删除）。
    fn temp_secrets(tag: &str) -> (PathBuf, Arc<SecretsStore>) {
        let dir = std::env::temp_dir().join(format!(
            "zynova-auth-test-{tag}-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(SecretsStore::load(dir.join("secrets.toml")));
        (dir, store)
    }

    fn manager_with(tag: &str) -> (PathBuf, AccountManager) {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let (dir, secrets) = temp_secrets(tag);
        (dir, AccountManager::new(db, secrets))
    }

    #[test]
    fn offline_crud_and_launch() {
        let (dir, mgr) = manager_with("offline");
        let acc = mgr.add_offline("Notch").unwrap();
        assert_eq!(acc.kind, KIND_OFFLINE);
        assert_eq!(acc.uuid, offline_uuid("Notch").to_string());

        let all = mgr.list().unwrap();
        assert_eq!(all.len(), 1);
        assert!(!all[0].is_current);

        mgr.set_current(&acc.id).unwrap();
        assert_eq!(mgr.current().unwrap().as_deref(), Some(acc.id.as_str()));
        assert!(mgr.list().unwrap()[0].is_current);

        let lp = mgr.launch_profile(&acc.id).unwrap();
        assert_eq!(lp.username, "Notch");
        assert_eq!(lp.uuid, acc.uuid);
        assert_eq!(lp.access_token, "0");
        assert_eq!(lp.user_type, USER_TYPE_LEGACY);

        // 同名离线账号：玩家 UUID 相同、账号 ID 不同
        let acc2 = mgr.add_offline("Notch").unwrap();
        assert_ne!(acc2.id, acc.id);
        assert_eq!(acc2.uuid, acc.uuid);

        // 删除当前账号后 current 清空，launch_profile 报账号不存在
        mgr.remove(&acc.id).unwrap();
        assert!(mgr.current().unwrap().is_none());
        assert_eq!(mgr.list().unwrap().len(), 1);
        assert!(mgr.launch_profile(&acc.id).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_current_unknown_account_fails() {
        let (dir, mgr) = manager_with("unknown");
        assert!(mgr.set_current("no-such-id").is_err());
        assert!(mgr.current().unwrap().is_none());
        assert!(mgr.remove("no-such-id").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn microsoft_launch_reads_secret_and_checks_expiry() {
        let (dir, mgr) = manager_with("ms");
        let uuid = "00000000-0000-0000-0000-00000000abcd";
        let row = AccountRow {
            id: "ms-1".to_string(),
            kind: KIND_MICROSOFT.to_string(),
            username: "Steve".to_string(),
            uuid: uuid.to_string(),
            extra: format!(
                r#"{{"token_expires_at_millis":{}}}"#,
                now_millis() + 3_600_000
            ),
        };
        mgr.db.upsert_account(&row, now_millis()).unwrap();
        // 未写入令牌 → 明确报错
        assert!(mgr.launch_profile("ms-1").is_err());
        // 写入令牌后可用
        mgr.secrets
            .set(ms_access_key(uuid).as_str(), "mc-token-1")
            .unwrap();
        let lp = mgr.launch_profile("ms-1").unwrap();
        assert_eq!(lp.access_token, "mc-token-1");
        assert_eq!(lp.user_type, USER_TYPE_MSA);
        assert_eq!(lp.username, "Steve");
        // 令牌过期 → 明确提示需要刷新
        let mut expired = row.clone();
        expired.extra = format!(r#"{{"token_expires_at_millis":{}}}"#, now_millis() - 1_000);
        mgr.db.upsert_account(&expired, now_millis()).unwrap();
        let err = mgr.launch_profile("ms-1").unwrap_err();
        assert!(err.to_string().contains("过期"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn authlib_launch_reads_secret_and_remove_cleans() {
        let (dir, mgr) = manager_with("authlib");
        let row = AccountRow {
            id: "al-1".to_string(),
            kind: KIND_AUTHLIB.to_string(),
            username: "Alex".to_string(),
            uuid: "11111111-2222-3333-4444-555555555555".to_string(),
            extra: r#"{"server_url":"https://auth.example.com/api/yggdrasil"}"#.to_string(),
        };
        mgr.db.upsert_account(&row, now_millis()).unwrap();
        mgr.secrets
            .set(
                authlib_access_key("auth.example.com", &row.uuid).as_str(),
                "al-token",
            )
            .unwrap();
        let lp = mgr.launch_profile("al-1").unwrap();
        assert_eq!(lp.access_token, "al-token");
        assert_eq!(lp.user_type, USER_TYPE_MSA);
        // 删除账号应清理其凭据
        mgr.remove("al-1").unwrap();
        assert!(mgr.secrets.keys().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_cleans_microsoft_secrets_and_current() {
        let (dir, mgr) = manager_with("ms-clean");
        let uuid = "aaaa-bbbb";
        let row = AccountRow {
            id: "ms-x".to_string(),
            kind: KIND_MICROSOFT.to_string(),
            username: "S".to_string(),
            uuid: uuid.to_string(),
            extra: "{}".to_string(),
        };
        mgr.db.upsert_account(&row, now_millis()).unwrap();
        mgr.set_current("ms-x").unwrap();
        mgr.secrets.set(ms_access_key(uuid).as_str(), "a").unwrap();
        mgr.secrets.set(ms_refresh_key(uuid).as_str(), "r").unwrap();
        mgr.remove("ms-x").unwrap();
        assert!(mgr.secrets.keys().is_empty());
        assert!(mgr.current().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_microsoft_session_roundtrip() {
        let (dir, mgr) = manager_with("ms-save");
        let session = MicrosoftSession {
            access_token: "mc-t".to_string(),
            refresh_token: Some("rt-t".to_string()),
            expires_at_millis: now_millis() + 3_600_000,
            profile: McProfile {
                id: "prof-1".to_string(),
                name: "Notch".to_string(),
                skins: vec![McSkin {
                    id: "s".to_string(),
                    state: "ACTIVE".to_string(),
                    url: "https://textures.example.com/1.png".to_string(),
                    variant: "slim".to_string(),
                }],
                capes: vec![],
            },
        };
        let id = mgr.save_microsoft_session(&session).unwrap();
        let lp = mgr.launch_profile(&id).unwrap();
        assert_eq!(lp.access_token, "mc-t");
        assert_eq!(lp.username, "Notch");
        assert_eq!(lp.user_type, USER_TYPE_MSA);
        // 再次保存同一档案 → 幂等
        let id2 = mgr.save_microsoft_session(&session).unwrap();
        assert_eq!(id, id2);
        assert_eq!(mgr.list().unwrap().len(), 1);
        // 刷新令牌已进凭据仓
        assert_eq!(
            mgr.secrets
                .get(ms_refresh_key("prof-1").as_str())
                .as_deref(),
            Some("rt-t")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_profile_debug_never_leaks_token() {
        let lp = LaunchProfile {
            username: "Steve".to_string(),
            uuid: "uuid".to_string(),
            access_token: "SUPER-SECRET-TOKEN".to_string(),
            user_type: USER_TYPE_MSA.to_string(),
        };
        let dbg = format!("{lp:?}");
        assert!(!dbg.contains("SUPER-SECRET-TOKEN"));
        assert!(dbg.contains("Steve"));
    }
}
