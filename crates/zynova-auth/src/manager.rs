// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 账号管理器：增删查、当前账号、启动信息统一出口与令牌刷新调度。
//!
//! - 结构化账号信息存 SQLite（[`AccountRow`]；非敏感字段进 `extra` JSON）；
//! - 敏感令牌只存 [`SecretsStore`](zynova_config::SecretsStore)，键名见
//!   [`ms_refresh_key`] / [`ms_access_key`] / [`authlib_access_key`]；
//! - [`LaunchProfile`] 是 game::launch 获取启动账号信息的统一出口；
//! - 令牌过期检查与刷新通过 [`TokenRefresh`] trait 分发
//!   （微软 / authlib 各有实现，可注册扩展）。

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::RwLock;
use uuid::Uuid;
use zynova_config::SecretsStore;
use zynova_core::util::now_millis;
use zynova_core::{CoreError, CoreResult};
use zynova_storage::{AccountRow, Database};

use crate::authlib::{normalize_server_root, AuthResult, AuthlibTokenRefresher, YggProfile};
use crate::impl_redacted_debug;
use crate::microsoft::{MicrosoftLogin, MicrosoftTokenRefresher};
use crate::offline::offline_profile;

/// 账号类型：离线。
pub const KIND_OFFLINE: &str = "offline";
/// 账号类型：微软。
pub const KIND_MICROSOFT: &str = "microsoft";
/// 账号类型：authlib-injector 外置。
pub const KIND_AUTHLIB: &str = "authlib";
/// 「当前账号」在数据库 kv 表中的键名。
pub const CURRENT_ACCOUNT_KEY: &str = "auth.current";

/// 微软账号 OAuth 刷新令牌的凭据仓键名（`ms:<uuid>:refresh`）。
pub fn ms_refresh_key(uuid: &str) -> String {
    format!("ms:{uuid}:refresh")
}

/// 微软账号 Minecraft 访问令牌的凭据仓键名（`ms:<uuid>:access`）。
pub fn ms_access_key(uuid: &str) -> String {
    format!("ms:{uuid}:access")
}

/// authlib 账号访问令牌的凭据仓键名（`authlib:<uuid>:access`）。
pub fn authlib_access_key(uuid: &str) -> String {
    format!("authlib:{uuid}:access")
}

/// 把 32 位无连字符 / 36 位带连字符的 UUID 文本统一为带连字符小写形式。
///
/// 大小写不敏感；其余格式一律拒绝（用于校验服务端返回的档案 ID）。
pub fn normalize_uuid_dashed(input: &str) -> CoreResult<String> {
    let lowered = input.trim().to_lowercase();
    let hex: String = lowered.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() == 32 {
        if lowered.len() == 32 {
            return Ok(format!(
                "{}-{}-{}-{}-{}",
                &hex[0..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..32]
            ));
        }
        if lowered.len() == 36 && lowered.matches('-').count() == 4 {
            let bytes = lowered.as_bytes();
            if (bytes[8], bytes[13], bytes[18], bytes[23]) == (b'-', b'-', b'-', b'-') {
                return Ok(lowered);
            }
        }
    }
    Err(CoreError::auth(format!("无法识别的 UUID 格式：{input}")))
}

/// 去掉 UUID 中的连字符（启动参数 `auth_uuid` / `--uuid` 使用无连字符形式）。
pub fn uuid_undashed(uuid: &str) -> String {
    uuid.chars().filter(|c| *c != '-').collect()
}

/// 账号非敏感扩展信息（序列化后存入 `AccountRow.extra`）。
///
/// 敏感令牌绝不允许放进这里——一律走凭据仓。
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AccountExtra {
    /// 令牌过期时间（Unix 毫秒）；authlib 令牌无固定过期时间时可为空。
    pub expires_at: Option<i64>,
    /// Xbox 用户哈希（uhs / xuid）。
    pub xuid: Option<String>,
    /// 外置验证服务器根地址（以 `/` 结尾）。
    pub authlib_server: Option<String>,
    /// 外置验证 clientToken（服务器用于配对刷新，非机密）。
    ///
    /// 序列化名用 `client_id`：避免 JSON 中出现 "token" 字样，与"extra 不含令牌"
    /// 的约定保持一致（读取旧数据时兼容 `client_token`）。
    #[serde(rename = "client_id", alias = "client_token")]
    pub client_token: Option<String>,
    /// 当前皮肤地址。
    pub skin_url: Option<String>,
    /// 皮肤模型：`classic` / `slim`。
    pub skin_variant: Option<String>,
}

impl AccountExtra {
    /// 从数据库 `extra` 字段解析；空值或解析失败时回退为默认值（宽容处理，向前兼容）。
    pub fn parse(raw: &str) -> Self {
        if raw.trim().is_empty() {
            return Self::default();
        }
        serde_json::from_str(raw).unwrap_or_default()
    }

    /// 序列化为 JSON 字符串（存入 `AccountRow.extra`）。
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}

/// 启动参数 `user_type` 的取值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserType {
    /// 微软账号。
    Msa,
    /// 外置验证账号（authlib-injector，会话形式与旧 Mojang 会话一致）。
    Mojang,
    /// 遗留 / 未知类型的兜底。
    Legacy,
    /// 离线账号。
    Offline,
}

impl UserType {
    /// 启动参数中的字符串形式。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Msa => "msa",
            Self::Mojang => "mojang",
            Self::Legacy => "legacy",
            Self::Offline => "offline",
        }
    }
}

impl fmt::Display for UserType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 启动游戏所需的账号信息（game::launch 的统一出口）。
#[derive(Clone)]
pub struct LaunchProfile {
    /// 玩家名。
    pub username: String,
    /// 游戏 UUID（带连字符小写）。
    pub uuid: String,
    /// 访问令牌（离线账号为占位符 `"0"`；敏感字段）。
    pub access_token: String,
    /// 用户类型。
    pub user_type: UserType,
    /// 外置验证服务器根地址（仅外置账号有）。
    pub authlib_server: Option<String>,
}

impl LaunchProfile {
    /// 无连字符的 UUID（启动参数 `auth_uuid` / `--uuid` 使用该形式）。
    pub fn uuid_undashed(&self) -> String {
        uuid_undashed(&self.uuid)
    }
}

impl_redacted_debug!(LaunchProfile {
    show: [username, uuid, user_type, authlib_server],
    hide: [access_token],
});

/// 生成用于日志的账号摘要：只包含非敏感字段，绝不包含令牌。
///
/// 模块内所有 `tracing` 输出一律经过它（或只打独立非敏感字段）。
pub fn account_log_summary(account: &AccountRow) -> String {
    format!(
        "账号[id={}, kind={}, user={}, uuid={}]",
        account.id, account.kind, account.username, account.uuid
    )
}

/// 令牌刷新器：每种登录方式各实现一个，由 [`AccountManager`] 统一调度。
#[async_trait]
pub trait TokenRefresh: Send + Sync {
    /// 实现者负责的账号类型（与 `AccountRow.kind` 一致）。
    fn kind(&self) -> &'static str;

    /// 判断账号令牌是否需要刷新。
    ///
    /// `now_millis` 为当前 Unix 毫秒时间戳，由调用方传入以便测试。
    fn needs_refresh(&self, account: &AccountRow, now_millis: i64) -> bool;

    /// 执行刷新：从凭据仓读取旧令牌，换取新令牌并写回凭据仓。
    ///
    /// 返回新的过期时间（Unix 毫秒）；该类型没有固定过期时间时返回 `None`
    /// （管理器会保留原 `extra.expires_at` 不变）。
    async fn refresh(
        &self,
        account: &AccountRow,
        secrets: &SecretsStore,
    ) -> CoreResult<Option<i64>>;
}

/// 账号管理器。线程安全（内部只持共享句柄），方法均为 `&self`。
pub struct AccountManager {
    db: Arc<Database>,
    secrets: Arc<SecretsStore>,
    /// 外置验证的 clientToken（每次安装固定一个随机值）。
    client_token: String,
    refreshers: RwLock<Vec<Arc<dyn TokenRefresh>>>,
}

impl AccountManager {
    /// 创建管理器并注册内置刷新器（微软 / authlib）。
    ///
    /// - `db` / `secrets`：存储与凭据仓句柄；
    /// - `http`：共享 HTTP 客户端（可用 [`crate::default_http_client`] 构建）；
    /// - `microsoft_client_id`：微软 OAuth 的 client_id（用户自填或项目常量）。
    pub fn new(
        db: Arc<Database>,
        secrets: Arc<SecretsStore>,
        http: reqwest::Client,
        microsoft_client_id: impl Into<String>,
    ) -> Self {
        let refreshers = vec![
            Arc::new(MicrosoftTokenRefresher::new(
                http.clone(),
                microsoft_client_id,
            )) as Arc<dyn TokenRefresh>,
            Arc::new(AuthlibTokenRefresher::new(http)) as Arc<dyn TokenRefresh>,
        ];
        Self {
            db,
            secrets,
            client_token: Uuid::new_v4().simple().to_string(),
            refreshers: RwLock::new(refreshers),
        }
    }

    /// 注册 / 替换某账号类型的刷新器（可扩展第三方登录方式）。
    pub fn register_refresher(&self, refresher: Arc<dyn TokenRefresh>) {
        let mut guard = self.refreshers.write();
        guard.retain(|existing| existing.kind() != refresher.kind());
        guard.push(refresher);
    }

    /// 数据库句柄。
    pub fn database(&self) -> &Arc<Database> {
        &self.db
    }

    /// 凭据仓句柄。
    pub fn secrets(&self) -> &Arc<SecretsStore> {
        &self.secrets
    }

    /// 本安装的外置验证 clientToken。
    pub fn client_token(&self) -> &str {
        &self.client_token
    }

    // ---------- 增 ----------

    /// 添加 / 更新离线账号（同名玩家幂等：直接复用离线 UUID 作为主键）。
    pub fn add_offline(&self, name: &str) -> CoreResult<AccountRow> {
        let profile = offline_profile(name)?;
        let row = AccountRow {
            id: profile.id.clone(),
            kind: KIND_OFFLINE.to_string(),
            username: profile.name,
            uuid: profile.uuid,
            extra: AccountExtra::default().to_json(),
        };
        self.db.upsert_account(&row, now_millis())?;
        tracing::info!("已保存离线账号: {}", account_log_summary(&row));
        Ok(row)
    }

    /// 保存一次完整微软登录的结果（令牌写入凭据仓，过期时间写入 extra）。
    pub fn add_microsoft(&self, login: &MicrosoftLogin) -> CoreResult<AccountRow> {
        let id = normalize_uuid_dashed(&login.profile.id)?;
        let mut extra = AccountExtra {
            expires_at: Some(now_millis() + login.mc_token.expires_in as i64 * 1000),
            xuid: Some(login.uhs.clone()),
            ..AccountExtra::default()
        };
        if let Some(skin) = login.profile.active_skin() {
            extra.skin_url = Some(skin.url.clone());
            extra.skin_variant = skin.variant.clone();
        }
        self.secrets
            .set(ms_refresh_key(&id), login.refresh_token.clone())?;
        self.secrets
            .set(ms_access_key(&id), login.mc_token.access_token.clone())?;
        let row = AccountRow {
            id: id.clone(),
            kind: KIND_MICROSOFT.to_string(),
            username: login.profile.name.clone(),
            uuid: id,
            extra: extra.to_json(),
        };
        self.db.upsert_account(&row, now_millis())?;
        tracing::info!("已保存微软账号: {}", account_log_summary(&row));
        Ok(row)
    }

    /// 保存外置账号登录结果（要求服务器已返回 selectedProfile）。
    ///
    /// 多角色账号请先从 `result.available_profiles` 中让用户选择角色，
    /// 再调用 [`Self::add_authlib_with_profile`]。
    pub fn add_authlib(&self, server_root: &str, result: &AuthResult) -> CoreResult<AccountRow> {
        let profile = result
            .selected_profile
            .as_ref()
            .ok_or_else(|| CoreError::auth("该账号拥有多个角色，请先选择角色后再保存"))?;
        self.add_authlib_with_profile(server_root, result, profile)
    }

    /// 保存外置账号登录结果（多角色账号由调用方指定角色）。
    pub fn add_authlib_with_profile(
        &self,
        server_root: &str,
        result: &AuthResult,
        profile: &YggProfile,
    ) -> CoreResult<AccountRow> {
        if server_root.trim().is_empty() {
            return Err(CoreError::auth("验证服务器地址不能为空"));
        }
        let id = normalize_uuid_dashed(&profile.id)?;
        let extra = AccountExtra {
            authlib_server: Some(normalize_server_root(server_root)),
            client_token: Some(if result.client_token.is_empty() {
                self.client_token.clone()
            } else {
                result.client_token.clone()
            }),
            ..AccountExtra::default()
        };
        self.secrets
            .set(authlib_access_key(&id), result.access_token.clone())?;
        let row = AccountRow {
            id: id.clone(),
            kind: KIND_AUTHLIB.to_string(),
            username: profile.name.clone(),
            uuid: id,
            extra: extra.to_json(),
        };
        self.db.upsert_account(&row, now_millis())?;
        tracing::info!("已保存外置账号: {}", account_log_summary(&row));
        Ok(row)
    }

    // ---------- 删 / 查 ----------

    /// 列出全部账号（按用户名排序，来自数据库）。
    pub fn list_accounts(&self) -> CoreResult<Vec<AccountRow>> {
        self.db.list_accounts()
    }

    /// 按 ID 查找账号。
    pub fn get_account(&self, id: &str) -> CoreResult<Option<AccountRow>> {
        Ok(self
            .db
            .list_accounts()?
            .into_iter()
            .find(|row| row.id == id))
    }

    /// 删除账号：清理数据库行、凭据仓令牌；若是当前账号则取消当前标记。
    pub fn remove_account(&self, id: &str) -> CoreResult<()> {
        if let Some(row) = self.get_account(id)? {
            if row.kind == KIND_MICROSOFT {
                self.secrets.remove(&ms_refresh_key(&row.uuid))?;
                self.secrets.remove(&ms_access_key(&row.uuid))?;
            } else if row.kind == KIND_AUTHLIB {
                self.secrets.remove(&authlib_access_key(&row.uuid))?;
            }
            self.db.delete_account(&row.id)?;
            if self.current_id()?.as_deref() == Some(row.id.as_str()) {
                self.db.kv_delete(CURRENT_ACCOUNT_KEY)?;
            }
            tracing::info!("已删除账号: {}", account_log_summary(&row));
        }
        Ok(())
    }

    // ---------- 当前账号 ----------

    /// 设置当前账号（必须已存在）。
    pub fn set_current(&self, id: &str) -> CoreResult<()> {
        let row = self.require_account(id)?;
        self.db.kv_set(CURRENT_ACCOUNT_KEY, &row.id)
    }

    /// 当前账号（未设置或已被删除时为 None）。
    pub fn current_account(&self) -> CoreResult<Option<AccountRow>> {
        match self.current_id()? {
            Some(id) => self.get_account(&id),
            None => Ok(None),
        }
    }

    fn current_id(&self) -> CoreResult<Option<String>> {
        self.db.kv_get(CURRENT_ACCOUNT_KEY)
    }

    // ---------- 启动信息 ----------

    /// 生成启动信息（不做网络操作，令牌直接读凭据仓）。
    ///
    /// 启动前如需自动续期，请改用 [`Self::prepare_launch`]。
    pub fn launch_profile(&self, id: &str) -> CoreResult<LaunchProfile> {
        let row = self.require_account(id)?;
        let extra = AccountExtra::parse(&row.extra);
        let (access_token, user_type) = match row.kind.as_str() {
            KIND_MICROSOFT => (
                self.require_secret(
                    &ms_access_key(&row.uuid),
                    "微软账号令牌缺失，请重新登录该账号",
                )?,
                UserType::Msa,
            ),
            KIND_AUTHLIB => (
                self.require_secret(
                    &authlib_access_key(&row.uuid),
                    "外置账号令牌缺失，请重新登录该账号",
                )?,
                UserType::Mojang,
            ),
            KIND_OFFLINE => ("0".to_string(), UserType::Offline),
            _ => ("0".to_string(), UserType::Legacy),
        };
        Ok(LaunchProfile {
            username: row.username,
            uuid: row.uuid,
            access_token,
            user_type,
            authlib_server: extra.authlib_server,
        })
    }

    fn require_secret(&self, key: &str, message: &str) -> CoreResult<String> {
        self.secrets
            .get(key)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| CoreError::auth(message.to_string()))
    }

    // ---------- 令牌刷新 ----------

    /// 生成启动信息；必要时先自动续期微软令牌（含网络操作）。
    pub async fn prepare_launch(&self, id: &str) -> CoreResult<LaunchProfile> {
        self.refresh_if_needed(id).await?;
        self.launch_profile(id)
    }

    /// 令牌过期检查与刷新入口：临近过期的微软账号自动续期，
    /// 其余情况不做网络操作。返回是否发生了刷新。
    pub async fn refresh_if_needed(&self, id: &str) -> CoreResult<bool> {
        let account = self.require_account(id)?;
        let Some(refresher) = self.refresher_for(&account.kind) else {
            return Ok(false);
        };
        if !refresher.needs_refresh(&account, now_millis()) {
            return Ok(false);
        }
        self.apply_refresh(&account, &*refresher).await?;
        Ok(true)
    }

    /// 手动刷新入口（`force = true` 时无视过期检查直接刷新）。
    pub async fn refresh_account(&self, id: &str, force: bool) -> CoreResult<bool> {
        let account = self.require_account(id)?;
        let refresher = self
            .refresher_for(&account.kind)
            .ok_or_else(|| CoreError::auth(format!("账号类型 {} 暂不支持刷新", account.kind)))?;
        if !force && !refresher.needs_refresh(&account, now_millis()) {
            return Ok(false);
        }
        self.apply_refresh(&account, &*refresher).await?;
        Ok(true)
    }

    async fn apply_refresh(
        &self,
        account: &AccountRow,
        refresher: &dyn TokenRefresh,
    ) -> CoreResult<()> {
        let new_expiry = refresher.refresh(account, &self.secrets).await?;
        if let Some(expiry) = new_expiry {
            let mut row = account.clone();
            let mut extra = AccountExtra::parse(&row.extra);
            extra.expires_at = Some(expiry);
            row.extra = extra.to_json();
            self.db.upsert_account(&row, now_millis())?;
        }
        tracing::info!("已刷新账号令牌: {}", account_log_summary(account));
        Ok(())
    }

    fn refresher_for(&self, kind: &str) -> Option<Arc<dyn TokenRefresh>> {
        self.refreshers
            .read()
            .iter()
            .find(|refresher| refresher.kind() == kind)
            .cloned()
    }

    fn require_account(&self, id: &str) -> CoreResult<AccountRow> {
        self.get_account(id)?
            .ok_or_else(|| CoreError::auth(format!("账号不存在: {id}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::{McProfile, McToken};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_secrets(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("zynova-auth-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("secrets.toml")
    }

    fn test_manager(tag: &str) -> AccountManager {
        let db = Database::open_in_memory().unwrap();
        let secrets = SecretsStore::load(temp_secrets(tag));
        AccountManager::new(
            Arc::new(db),
            Arc::new(secrets),
            reqwest::Client::new(),
            "test-client-id",
        )
    }

    fn cleanup(manager: &AccountManager) {
        if let Some(parent) = manager.secrets().path().parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    fn fixture_microsoft_login() -> MicrosoftLogin {
        let profile: McProfile = serde_json::from_str(
            r#"{
                "id": "a1b2c3d4e5f601728a9b0c1d2e3f4a5b",
                "name": "Steve",
                "skins": [
                    { "id": "s1", "state": "ACTIVE",
                      "url": "https://textures.example.com/skin.png", "variant": "CLASSIC" }
                ],
                "capes": []
            }"#,
        )
        .unwrap();
        MicrosoftLogin {
            profile,
            mc_token: McToken {
                access_token: "SECRET-MC-TOKEN".to_string(),
                expires_in: 86_400,
            },
            refresh_token: "SECRET-MS-REFRESH".to_string(),
            uhs: "1234567890".to_string(),
        }
    }

    fn fixture_authlib_result() -> AuthResult {
        serde_json::from_str(
            r#"{
                "accessToken": "SECRET-AUTHLIB-TOKEN",
                "clientToken": "SERVER-CLIENT-TOKEN",
                "selectedProfile": {
                    "id": "a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b",
                    "name": "Steve"
                }
            }"#,
        )
        .unwrap()
    }

    fn row_with_extra(kind: &str, extra: &AccountExtra) -> AccountRow {
        AccountRow {
            id: "x".to_string(),
            kind: kind.to_string(),
            username: "Steve".to_string(),
            uuid: "a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b".to_string(),
            extra: extra.to_json(),
        }
    }

    #[test]
    fn offline_crud_current_and_removal() {
        let manager = test_manager("offline-crud");
        let a = manager.add_offline("Steve").unwrap();
        let b = manager.add_offline("Alex").unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(manager.list_accounts().unwrap().len(), 2);

        manager.set_current(&b.id).unwrap();
        let current = manager.current_account().unwrap().unwrap();
        assert_eq!(current.id, b.id);
        assert_eq!(
            current.uuid,
            crate::offline::offline_game_uuid("Alex").to_string()
        );

        // 删除当前账号 → 当前标记应被清除，凭据仓无残留
        manager.remove_account(&b.id).unwrap();
        assert!(manager.current_account().unwrap().is_none());
        assert!(manager.get_account(&b.id).unwrap().is_none());
        assert_eq!(manager.list_accounts().unwrap().len(), 1);
        assert!(manager.secrets().keys().is_empty());

        assert!(manager.set_current("nope").is_err());
        cleanup(&manager);
    }

    #[test]
    fn microsoft_add_launch_and_removal() {
        let manager = test_manager("ms-launch");
        let row = manager.add_microsoft(&fixture_microsoft_login()).unwrap();

        assert_eq!(row.kind, "microsoft");
        assert_eq!(row.uuid, "a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b");
        // 令牌在凭据仓，extra 只有过期时间等非敏感字段
        assert_eq!(
            manager.secrets().get(&ms_access_key(&row.uuid)).as_deref(),
            Some("SECRET-MC-TOKEN")
        );
        assert_eq!(
            manager.secrets().get(&ms_refresh_key(&row.uuid)).as_deref(),
            Some("SECRET-MS-REFRESH")
        );
        let extra = AccountExtra::parse(&row.extra);
        assert!(extra.expires_at.unwrap_or(0) > now_millis());
        assert_eq!(extra.xuid.as_deref(), Some("1234567890"));
        assert_eq!(
            extra.skin_url.as_deref(),
            Some("https://textures.example.com/skin.png")
        );
        assert!(!row.extra.contains("SECRET"));

        let profile = manager.launch_profile(&row.id).unwrap();
        assert_eq!(profile.user_type, UserType::Msa);
        assert_eq!(profile.user_type.as_str(), "msa");
        assert_eq!(profile.access_token, "SECRET-MC-TOKEN");
        assert_eq!(profile.uuid_undashed(), "a1b2c3d4e5f601728a9b0c1d2e3f4a5b");

        // 日志摘要与 Debug 输出均不得包含令牌
        let summary = account_log_summary(&row);
        assert!(!summary.contains("SECRET-MC-TOKEN"));
        assert!(!summary.contains("SECRET-MS-REFRESH"));
        assert!(!format!("{profile:?}").contains("SECRET-MC-TOKEN"));

        manager.remove_account(&row.id).unwrap();
        assert!(manager.secrets().get(&ms_access_key(&row.uuid)).is_none());
        assert!(manager.secrets().get(&ms_refresh_key(&row.uuid)).is_none());
        cleanup(&manager);
    }

    #[test]
    fn authlib_add_launch_multi_role() {
        let manager = test_manager("authlib-launch");
        let multi: AuthResult = serde_json::from_str(
            r#"{
                "accessToken": "SECRET-AUTHLIB-TOKEN",
                "clientToken": "SERVER-CLIENT-TOKEN",
                "availableProfiles": [
                    { "id": "11111111-2222-3333-4444-555555555555", "name": "Alex" },
                    { "id": "66666666-7777-8888-9999-000000000000", "name": "Steve" }
                ]
            }"#,
        )
        .unwrap();
        // 未选择角色 → 拒绝保存
        assert!(manager
            .add_authlib("littleskin.cn/api/yggdrasil", &multi)
            .is_err());

        let chosen = &multi.available_profiles[1];
        let row = manager
            .add_authlib_with_profile("littleskin.cn/api/yggdrasil", &multi, chosen)
            .unwrap();
        let profile = manager.launch_profile(&row.id).unwrap();
        assert_eq!(profile.user_type, UserType::Mojang);
        assert_eq!(profile.user_type.as_str(), "mojang");
        assert_eq!(profile.access_token, "SECRET-AUTHLIB-TOKEN");
        assert_eq!(
            profile.authlib_server.as_deref(),
            Some("https://littleskin.cn/api/yggdrasil/")
        );

        // 单角色账号：selectedProfile 自动落库
        let single = fixture_authlib_result();
        let row2 = manager
            .add_authlib("https://littleskin.cn/api/yggdrasil", &single)
            .unwrap();
        assert_eq!(row2.username, "Steve");
        assert_eq!(
            manager
                .secrets()
                .get(&authlib_access_key(&row2.uuid))
                .as_deref(),
            Some("SECRET-AUTHLIB-TOKEN")
        );
        let extra = AccountExtra::parse(&row2.extra);
        assert_eq!(extra.client_token.as_deref(), Some("SERVER-CLIENT-TOKEN"));
        cleanup(&manager);
    }

    #[test]
    fn launch_profile_requires_tokens() {
        let manager = test_manager("missing-token");
        let row = manager.add_microsoft(&fixture_microsoft_login()).unwrap();
        // 人为清空访问令牌 → 启动信息生成应明确报错
        manager.secrets().remove(&ms_access_key(&row.uuid)).unwrap();
        let err = manager.launch_profile(&row.id).unwrap_err();
        assert!(err.to_string().contains("重新登录"));
        cleanup(&manager);
    }

    #[test]
    fn needs_refresh_microsoft_margin() {
        let refresher = MicrosoftTokenRefresher::new(reqwest::Client::new(), "cid");
        let now = now_millis();
        let far = AccountExtra {
            expires_at: Some(now + 30 * 60 * 1000),
            ..AccountExtra::default()
        };
        let near = AccountExtra {
            expires_at: Some(now + 60 * 1000),
            ..AccountExtra::default()
        };
        let none = AccountExtra::default();
        assert!(!refresher.needs_refresh(&row_with_extra("microsoft", &far), now));
        assert!(refresher.needs_refresh(&row_with_extra("microsoft", &near), now));
        assert!(refresher.needs_refresh(&row_with_extra("microsoft", &none), now));
    }

    #[test]
    fn needs_refresh_authlib_has_no_fixed_expiry() {
        let refresher = AuthlibTokenRefresher::new(reqwest::Client::new());
        let now = now_millis();
        let none = AccountExtra::default();
        assert!(!refresher.needs_refresh(&row_with_extra("authlib", &none), now));
        let past = AccountExtra {
            expires_at: Some(now - 1000),
            ..AccountExtra::default()
        };
        assert!(refresher.needs_refresh(&row_with_extra("authlib", &past), now));
    }

    #[test]
    fn refresher_registry_replaces_by_kind() {
        let manager = test_manager("registry");
        assert!(manager.refresher_for("microsoft").is_some());
        assert!(manager.refresher_for("authlib").is_some());
        assert!(manager.refresher_for("offline").is_none());
        manager.register_refresher(Arc::new(AuthlibTokenRefresher::new(reqwest::Client::new())));
        // 同类型替换后仍然恰好一个
        let count = manager
            .refreshers
            .read()
            .iter()
            .filter(|r| r.kind() == "authlib")
            .count();
        assert_eq!(count, 1);
        cleanup(&manager);
    }

    #[test]
    fn uuid_helpers() {
        assert_eq!(
            normalize_uuid_dashed("A1B2C3D4E5F601728A9B0C1D2E3F4A5B").unwrap(),
            "a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b"
        );
        assert_eq!(
            normalize_uuid_dashed("a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b").unwrap(),
            "a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b"
        );
        assert!(normalize_uuid_dashed("not-a-uuid").is_err());
        assert!(normalize_uuid_dashed("").is_err());
        assert_eq!(
            uuid_undashed("a1b2c3d4-e5f6-0172-8a9b-0c1d2e3f4a5b"),
            "a1b2c3d4e5f601728a9b0c1d2e3f4a5b"
        );
    }

    #[test]
    fn user_type_strings() {
        assert_eq!(UserType::Msa.as_str(), "msa");
        assert_eq!(UserType::Mojang.as_str(), "mojang");
        assert_eq!(UserType::Legacy.as_str(), "legacy");
        assert_eq!(UserType::Offline.as_str(), "offline");
        assert_eq!(UserType::Offline.to_string(), "offline");
    }

    #[test]
    fn account_extra_roundtrip() {
        let extra = AccountExtra {
            expires_at: Some(12345),
            xuid: Some("uhs".to_string()),
            authlib_server: Some("https://x/".to_string()),
            ..AccountExtra::default()
        };
        let json = extra.to_json();
        assert!(!json.contains("token"));
        assert_eq!(AccountExtra::parse(&json).expires_at, Some(12345));
        assert_eq!(AccountExtra::parse("").expires_at, None);
        assert_eq!(AccountExtra::parse("not-json").skin_url, None);
    }
}
