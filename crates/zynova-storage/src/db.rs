// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 数据库实现：连接管理、迁移与各领域数据访问。

use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use rusqlite::Connection;
use zynova_core::{CoreError, CoreResult};

/// 下载历史行。
#[derive(Debug, Clone, serde::Serialize)]
pub struct DownloadRow {
    pub id: String,
    pub name: String,
    pub url: String,
    pub dest: String,
    pub size: Option<u64>,
    pub sha1: Option<String>,
    pub status: String,
    pub error: Option<String>,
}

/// 批量记录下载任务时的单条输入（见 [`Database::record_downloads_started`]）。
pub struct DownloadStart {
    pub id: String,
    pub name: String,
    pub url: String,
    pub dest: String,
    pub size: Option<u64>,
    pub sha1: Option<String>,
    pub created_at: i64,
}

/// 游戏实例行。
#[derive(Debug, Clone, serde::Serialize)]
pub struct InstanceRow {
    pub id: String,
    pub name: String,
    pub game_version: String,
    /// vanilla / fabric / quilt / forge / neoforge
    pub loader: String,
    pub loader_version: Option<String>,
    pub java_major: Option<i64>,
    pub created_at: i64,
    pub last_played: Option<i64>,
    pub notes: String,
}

/// 账号行。`extra` 为领域侧 JSON（刷新令牌等敏感字段由凭据仓保存，不进这里）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct AccountRow {
    pub id: String,
    /// offline / microsoft / authlib
    pub kind: String,
    pub username: String,
    pub uuid: String,
    pub extra: String,
}

/// AI 会话行。
#[derive(Debug, Clone, serde::Serialize)]
pub struct ConversationRow {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// AI 消息行。role: system / user / assistant / tool
#[derive(Debug, Clone, serde::Serialize)]
pub struct MessageRow {
    pub id: i64,
    pub conversation_id: String,
    pub role: String,
    pub content: String,
    pub tool_name: Option<String>,
    pub created_at: i64,
}

/// schema 迁移：每项 (目标版本, SQL)。只追加，不修改历史项。
const MIGRATIONS: &[(i64, &str)] = &[(
    1,
    r#"
CREATE TABLE IF NOT EXISTS download_history (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    dest TEXT NOT NULL,
    size INTEGER,
    sha1 TEXT,
    status TEXT NOT NULL,
    error TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_dl_status ON download_history(status);
CREATE INDEX IF NOT EXISTS idx_dl_updated ON download_history(updated_at);

CREATE TABLE IF NOT EXISTS kv (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS instances (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    game_version TEXT NOT NULL,
    loader TEXT NOT NULL DEFAULT 'vanilla',
    loader_version TEXT,
    java_major INTEGER,
    created_at INTEGER NOT NULL,
    last_played INTEGER,
    notes TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS accounts (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    username TEXT NOT NULL,
    uuid TEXT NOT NULL,
    extra TEXT NOT NULL DEFAULT '{}',
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ai_conversations (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ai_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id TEXT NOT NULL REFERENCES ai_conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    tool_name TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_msg_conv ON ai_messages(conversation_id);

CREATE TABLE IF NOT EXISTS resource_cache (
    source TEXT NOT NULL,
    remote_id TEXT NOT NULL,
    payload TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (source, remote_id)
);
"#,
)];

/// 数据库句柄。内部一把锁串行化访问（启动器场景查询都很快）。
pub struct Database {
    conn: Mutex<Connection>,
    #[allow(dead_code)]
    path: PathBuf,
}

impl Database {
    /// 打开（或创建）磁盘数据库并执行迁移。
    pub fn open(path: &Path) -> CoreResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).map_err(sql_err)?;
        Self::setup(conn, path.to_path_buf())
    }

    /// 内存数据库（测试用）。
    pub fn open_in_memory() -> CoreResult<Self> {
        let conn = Connection::open_in_memory().map_err(sql_err)?;
        Self::setup(conn, PathBuf::from(":memory:"))
    }

    fn setup(conn: Connection, path: PathBuf) -> CoreResult<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(sql_err)?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(sql_err)?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(sql_err)?;
        let db = Self {
            conn: Mutex::new(conn),
            path,
        };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> CoreResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(sql_err)?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(sql_err)?;
        let latest = MIGRATIONS.last().map(|(v, _)| *v).unwrap_or(0);
        for (target, sql) in MIGRATIONS {
            if *target > version {
                tx.execute_batch(sql).map_err(sql_err)?;
            }
        }
        tx.pragma_update(None, "user_version", latest)
            .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;
        Ok(())
    }

    // ---------- kv ----------

    pub fn kv_get(&self, key: &str) -> CoreResult<Option<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT value FROM kv WHERE key = ?1")
            .map_err(sql_err)?;
        let mut rows = stmt.query([key]).map_err(sql_err)?;
        match rows.next().map_err(sql_err)? {
            Some(row) => Ok(Some(row.get(0).map_err(sql_err)?)),
            None => Ok(None),
        }
    }

    pub fn kv_set(&self, key: &str, value: &str) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    pub fn kv_delete(&self, key: &str) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM kv WHERE key = ?1", [key])
            .map_err(sql_err)?;
        Ok(())
    }

    // ---------- 下载历史 ----------

    #[allow(clippy::too_many_arguments)]
    pub fn record_download_started(
        &self,
        id: &str,
        name: &str,
        url: &str,
        dest: &str,
        size: Option<u64>,
        sha1: Option<&str>,
        created_at: i64,
    ) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO download_history(id, name, url, dest, size, sha1, status, error, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'queued', NULL, ?7, ?7)",
            rusqlite::params![
                id,
                name,
                url,
                dest,
                size.map(|s| s as i64),
                sha1,
                created_at
            ],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    /// 批量记录下载任务（单事务）：安装版本时会一次入队上千个库/资产任务，
    /// 逐条自动提交会带来成百上千次事务开销。
    pub fn record_downloads_started(&self, items: &[DownloadStart]) -> CoreResult<()> {
        if items.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(sql_err)?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR REPLACE INTO download_history(id, name, url, dest, size, sha1, status, error, created_at, updated_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'queued', NULL, ?7, ?7)",
                )
                .map_err(sql_err)?;
            for it in items {
                stmt.execute(rusqlite::params![
                    it.id.as_str(),
                    it.name.as_str(),
                    it.url.as_str(),
                    it.dest.as_str(),
                    it.size.map(|s| s as i64),
                    it.sha1.as_deref(),
                    it.created_at
                ])
                .map_err(sql_err)?;
            }
        }
        tx.commit().map_err(sql_err)?;
        Ok(())
    }

    pub fn set_download_status(
        &self,
        id: &str,
        status: &str,
        error: Option<&str>,
        size: Option<u64>,
        updated_at: i64,
    ) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE download_history SET status = ?2, error = ?3,
             size = COALESCE(?4, size), updated_at = ?5 WHERE id = ?1",
            rusqlite::params![id, status, error, size.map(|s| s as i64), updated_at],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    /// 未完成任务（含 paused / running / queued / retrying），启动时用于恢复。
    pub fn unfinished_downloads(&self) -> CoreResult<Vec<DownloadRow>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, url, dest, size, sha1, status, error
                 FROM download_history
                 WHERE status IN ('queued','running','retrying','paused')
                 ORDER BY created_at ASC",
            )
            .map_err(sql_err)?;
        let rows = stmt
            .query_map([], row_to_download)
            .map_err(sql_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_err)?;
        Ok(rows)
    }

    /// 最近下载历史。
    pub fn download_history(&self, limit: u32) -> CoreResult<Vec<DownloadRow>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, url, dest, size, sha1, status, error
                 FROM download_history ORDER BY updated_at DESC LIMIT ?1",
            )
            .map_err(sql_err)?;
        let rows = stmt
            .query_map([limit], row_to_download)
            .map_err(sql_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_err)?;
        Ok(rows)
    }

    // ---------- 实例 ----------

    pub fn upsert_instance(&self, r: &InstanceRow) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO instances(id, name, game_version, loader, loader_version, java_major, created_at, last_played, notes)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               game_version = excluded.game_version,
               loader = excluded.loader,
               loader_version = excluded.loader_version,
               java_major = excluded.java_major,
               last_played = excluded.last_played,
               notes = excluded.notes",
            rusqlite::params![
                r.id,
                r.name,
                r.game_version,
                r.loader,
                r.loader_version,
                r.java_major,
                r.created_at,
                r.last_played,
                r.notes
            ],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    pub fn list_instances(&self) -> CoreResult<Vec<InstanceRow>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, game_version, loader, loader_version, java_major,
                        created_at, last_played, notes
                 FROM instances ORDER BY last_played DESC, created_at DESC",
            )
            .map_err(sql_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(InstanceRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    game_version: row.get(2)?,
                    loader: row.get(3)?,
                    loader_version: row.get(4)?,
                    java_major: row.get(5)?,
                    created_at: row.get(6)?,
                    last_played: row.get(7)?,
                    notes: row.get(8)?,
                })
            })
            .map_err(sql_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_err)?;
        Ok(rows)
    }

    pub fn delete_instance(&self, id: &str) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM instances WHERE id = ?1", [id])
            .map_err(sql_err)?;
        Ok(())
    }

    // ---------- 账号 ----------

    pub fn upsert_account(&self, r: &AccountRow, updated_at: i64) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO accounts(id, kind, username, uuid, extra, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
               kind = excluded.kind,
               username = excluded.username,
               uuid = excluded.uuid,
               extra = excluded.extra,
               updated_at = excluded.updated_at",
            rusqlite::params![r.id, r.kind, r.username, r.uuid, r.extra, updated_at],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    pub fn list_accounts(&self) -> CoreResult<Vec<AccountRow>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT id, kind, username, uuid, extra FROM accounts ORDER BY username")
            .map_err(sql_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AccountRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    username: row.get(2)?,
                    uuid: row.get(3)?,
                    extra: row.get(4)?,
                })
            })
            .map_err(sql_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_err)?;
        Ok(rows)
    }

    pub fn delete_account(&self, id: &str) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM accounts WHERE id = ?1", [id])
            .map_err(sql_err)?;
        Ok(())
    }

    // ---------- AI 会话 ----------

    pub fn create_conversation(&self, r: &ConversationRow) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO ai_conversations(id, title, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET title = excluded.title, updated_at = excluded.updated_at",
            rusqlite::params![r.id, r.title, r.created_at, r.updated_at],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    pub fn list_conversations(&self) -> CoreResult<Vec<ConversationRow>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT id, title, created_at, updated_at FROM ai_conversations ORDER BY updated_at DESC")
            .map_err(sql_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ConversationRow {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    created_at: row.get(2)?,
                    updated_at: row.get(3)?,
                })
            })
            .map_err(sql_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_err)?;
        Ok(rows)
    }

    pub fn delete_conversation(&self, id: &str) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM ai_messages WHERE conversation_id = ?1", [id])
            .map_err(sql_err)?;
        conn.execute("DELETE FROM ai_conversations WHERE id = ?1", [id])
            .map_err(sql_err)?;
        Ok(())
    }

    /// 追加消息，返回消息 id。
    pub fn append_message(&self, r: &MessageRow) -> CoreResult<i64> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(sql_err)?;
        tx.execute(
            "INSERT INTO ai_messages(conversation_id, role, content, tool_name, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                r.conversation_id,
                r.role,
                r.content,
                r.tool_name,
                r.created_at
            ],
        )
        .map_err(sql_err)?;
        let msg_id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE ai_conversations SET updated_at = ?2 WHERE id = ?1",
            rusqlite::params![r.conversation_id, r.created_at],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;
        Ok(msg_id)
    }

    pub fn list_messages(&self, conversation_id: &str) -> CoreResult<Vec<MessageRow>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, conversation_id, role, content, tool_name, created_at
                 FROM ai_messages WHERE conversation_id = ?1 ORDER BY id ASC",
            )
            .map_err(sql_err)?;
        let rows = stmt
            .query_map([conversation_id], |row| {
                Ok(MessageRow {
                    id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    role: row.get(2)?,
                    content: row.get(3)?,
                    tool_name: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })
            .map_err(sql_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_err)?;
        Ok(rows)
    }

    // ---------- 资源缓存 ----------

    pub fn cache_put(
        &self,
        source: &str,
        remote_id: &str,
        payload: &str,
        fetched_at: i64,
    ) -> CoreResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO resource_cache(source, remote_id, payload, fetched_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(source, remote_id) DO UPDATE SET
               payload = excluded.payload, fetched_at = excluded.fetched_at",
            rusqlite::params![source, remote_id, payload, fetched_at],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    /// 读取缓存；超过 `max_age_millis` 视为过期返回 None（惰性过期）。
    pub fn cache_get(
        &self,
        source: &str,
        remote_id: &str,
        max_age_millis: i64,
        now: i64,
    ) -> CoreResult<Option<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT payload, fetched_at FROM resource_cache WHERE source = ?1 AND remote_id = ?2")
            .map_err(sql_err)?;
        let mut rows = stmt.query([source, remote_id]).map_err(sql_err)?;
        match rows.next().map_err(sql_err)? {
            Some(row) => {
                let payload: String = row.get(0).map_err(sql_err)?;
                let fetched_at: i64 = row.get(1).map_err(sql_err)?;
                if now - fetched_at <= max_age_millis {
                    Ok(Some(payload))
                } else {
                    Ok(None)
                }
            }
            None => Ok(None),
        }
    }
}

fn row_to_download(row: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadRow> {
    Ok(DownloadRow {
        id: row.get(0)?,
        name: row.get(1)?,
        url: row.get(2)?,
        dest: row.get(3)?,
        size: row.get::<_, Option<i64>>(4)?.map(|s| s.max(0) as u64),
        sha1: row.get(5)?,
        status: row.get(6)?,
        error: row.get(7)?,
    })
}

fn sql_err(e: rusqlite::Error) -> CoreError {
    CoreError::storage(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_apply_and_kv_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.kv_get("k").unwrap().is_none());
        db.kv_set("k", "v1").unwrap();
        db.kv_set("k", "v2").unwrap();
        assert_eq!(db.kv_get("k").unwrap().as_deref(), Some("v2"));
        db.kv_delete("k").unwrap();
        assert!(db.kv_get("k").unwrap().is_none());
    }

    #[test]
    fn download_history_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        db.record_download_started(
            "t1",
            "file.jar",
            "https://x/f.jar",
            "/tmp/f.jar",
            Some(100),
            Some("abc"),
            1,
        )
        .unwrap();
        db.set_download_status("t1", "running", None, None, 2)
            .unwrap();
        db.set_download_status("t1", "completed", None, Some(120), 3)
            .unwrap();
        let rows = db.unfinished_downloads().unwrap();
        assert!(rows.is_empty());
        let hist = db.download_history(10).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].status, "completed");
        assert_eq!(hist[0].size, Some(120));
    }

    #[test]
    fn unfinished_downloads_includes_paused_and_running() {
        let db = Database::open_in_memory().unwrap();
        db.record_download_started("t1", "a", "u", "d", None, None, 1)
            .unwrap();
        db.set_download_status("t1", "running", None, None, 2)
            .unwrap();
        db.record_download_started("t2", "b", "u", "d", None, None, 3)
            .unwrap();
        db.set_download_status("t2", "paused", None, None, 4)
            .unwrap();
        db.record_download_started("t3", "c", "u", "d", None, None, 5)
            .unwrap();
        db.set_download_status("t3", "canceled", None, None, 6)
            .unwrap();
        let rows = db.unfinished_downloads().unwrap();
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn instance_crud() {
        let db = Database::open_in_memory().unwrap();
        let row = InstanceRow {
            id: "i1".into(),
            name: "生存服".into(),
            game_version: "1.21.4".into(),
            loader: "fabric".into(),
            loader_version: Some("0.16.9".into()),
            java_major: Some(21),
            created_at: 10,
            last_played: None,
            notes: String::new(),
        };
        db.upsert_instance(&row).unwrap();
        let mut r2 = row.clone();
        r2.name = "改名".into();
        db.upsert_instance(&r2).unwrap();
        let all = db.list_instances().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "改名");
        db.delete_instance("i1").unwrap();
        assert!(db.list_instances().unwrap().is_empty());
    }

    #[test]
    fn ai_messages_cascade_and_list() {
        let db = Database::open_in_memory().unwrap();
        db.create_conversation(&ConversationRow {
            id: "c1".into(),
            title: "测试".into(),
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
        db.append_message(&MessageRow {
            id: 0,
            conversation_id: "c1".into(),
            role: "user".into(),
            content: "你好".into(),
            tool_name: None,
            created_at: 2,
        })
        .unwrap();
        db.append_message(&MessageRow {
            id: 0,
            conversation_id: "c1".into(),
            role: "assistant".into(),
            content: "你好！".into(),
            tool_name: None,
            created_at: 3,
        })
        .unwrap();
        assert_eq!(db.list_messages("c1").unwrap().len(), 2);
        db.delete_conversation("c1").unwrap();
        assert!(db.list_messages("c1").unwrap().is_empty());
        assert!(db.list_conversations().unwrap().is_empty());
    }

    #[test]
    fn cache_ttl() {
        let db = Database::open_in_memory().unwrap();
        db.cache_put("modrinth", "p1", r#"{"slug":"p1"}"#, 1000)
            .unwrap();
        assert!(db
            .cache_get("modrinth", "p1", 2000, 2500)
            .unwrap()
            .is_some());
        assert!(db
            .cache_get("modrinth", "p1", 1000, 5000)
            .unwrap()
            .is_none());
    }
}
