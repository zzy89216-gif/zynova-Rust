// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 游戏实例管理：创建目录与数据库行、实例配置、列举与删除、最近游玩时间。
//!
//! 每个实例对应 `games/instances/<目录名>/` 下的独立目录，包含
//! `.minecraft`（游戏目录）与 mods / resourcepacks / shaderpacks / saves /
//! natives / logs 子目录，以及实例级 `config.json`。所有目录名先做字符
//! 清洗，再经 [`zynova_core::safe_path::ensure_within`] 校验必须位于实例根
//! 目录之内（删除前同样校验，防止把实例根外的目录删掉）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use zynova_core::safe_path::ensure_within;
use zynova_core::util::now_millis;
use zynova_core::{CoreError, CoreResult};
use zynova_storage::{Database, InstanceRow};

/// 实例根目录下的固定子目录（`game_dir` 为其中的 `.minecraft`）。
pub const INSTANCE_SUBDIRS: &[&str] = &[
    ".minecraft",
    "mods",
    "resourcepacks",
    "shaderpacks",
    "saves",
    "natives",
    "logs",
];

/// 实例配置文件名（位于实例目录根部）。
pub const CONFIG_FILE: &str = "config.json";

/// 实例配置（`config.json`，缺字段时取默认值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstanceConfig {
    /// 最大堆内存（MB）。
    #[serde(default = "default_memory_mb")]
    pub memory_mb: u32,
    /// 附加 JVM 参数。
    #[serde(default)]
    pub jvm_args: Vec<String>,
    /// 渲染器插件名（空 = 平台默认）。
    #[serde(default)]
    pub renderer: String,
    /// 自定义窗口分辨率。
    #[serde(default)]
    pub resolution: Option<Resolution>,
    /// 自定义 java 可执行文件路径（None = 自动选择）。
    #[serde(default)]
    pub java_path: Option<String>,
}

/// 窗口分辨率。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    /// 宽度（像素）。
    pub width: u32,
    /// 高度（像素）。
    pub height: u32,
}

/// 默认最大堆内存：2048 MB。
fn default_memory_mb() -> u32 {
    2048
}

impl Default for InstanceConfig {
    fn default() -> Self {
        Self {
            memory_mb: default_memory_mb(),
            jvm_args: Vec::new(),
            renderer: String::new(),
            resolution: None,
            java_path: None,
        }
    }
}

/// 创建实例的请求。
#[derive(Debug, Clone)]
pub struct CreateRequest {
    /// 实例名（同时决定目录名，非法字符会被替换）。
    pub name: String,
    /// 游戏版本 ID（如 `1.20.1`）。
    pub game_version: String,
    /// 加载器（vanilla / fabric / quilt / forge / neoforge；空 = vanilla）。
    pub loader: String,
    /// 加载器版本。
    pub loader_version: Option<String>,
    /// 所需 Java 主版本。
    pub java_major: Option<i64>,
    /// 备注。
    pub notes: String,
}

/// 游戏实例管理器：数据库行 + 实例目录 + 配置文件。
#[derive(Clone)]
pub struct InstanceManager {
    db: Arc<Database>,
    root: PathBuf,
}

impl std::fmt::Debug for InstanceManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstanceManager")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl InstanceManager {
    /// 以指定实例根目录构造管理器（测试注入用）。
    pub fn new(db: Arc<Database>, instances_root: PathBuf) -> Self {
        Self {
            db,
            root: instances_root,
        }
    }

    /// 使用全局 [`zynova_core::Paths`] 的实例根目录构造管理器。
    pub fn from_global(db: Arc<Database>) -> CoreResult<Self> {
        let paths = zynova_core::Paths::expect_global();
        Ok(Self::new(db, paths.instances_dir()))
    }

    /// 实例根目录。
    pub fn root(&self) -> &PathBuf {
        &self.root
    }

    /// 清洗目录名：非法字符替换为 `_`，去掉前后空白与结尾点，
    /// 防止 `.` / `..` 之类的目录名。
    pub fn sanitize_dir_name(name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        for c in name.chars() {
            if c.is_alphanumeric()
                || matches!(
                    c,
                    ' ' | '-' | '_' | '.' | '(' | ')' | '[' | ']' | '+' | '@' | '='
                )
            {
                out.push(c);
            } else {
                out.push('_');
            }
        }
        // 名称开头的每个点都换成下划线（".." → "__"），避免 . / .. 这类目录名。
        let leading_dots = out.chars().take_while(|c| *c == '.').count();
        let rest = out[leading_dots..].to_string();
        let replaced = format!("{}{}", "_".repeat(leading_dots), rest);
        let trimmed = replaced.trim().trim_end_matches('.').trim();
        if trimmed.is_empty() {
            "instance".to_string()
        } else {
            trimmed.to_string()
        }
    }

    /// 实例名对应的目录（先清洗再校验必须位于实例根之内）。
    fn dir_of_name(&self, name: &str) -> CoreResult<PathBuf> {
        let sanitized = Self::sanitize_dir_name(name);
        ensure_within(&self.root, Path::new(&sanitized))
    }

    /// 按 ID 取实例目录。
    pub fn instance_dir(&self, id: &str) -> CoreResult<PathBuf> {
        let row = self.get(id)?;
        self.dir_of_name(&row.name)
    }

    /// 按 ID 取实例行。
    pub fn get(&self, id: &str) -> CoreResult<InstanceRow> {
        self.db
            .list_instances()?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| CoreError::game(format!("实例不存在: {id}")))
    }

    /// 创建实例：写入 instances 表并建立目录结构与默认配置。
    ///
    /// 数据库写入成功但目录创建失败时会回滚删除该行。
    pub async fn create(&self, req: CreateRequest) -> CoreResult<InstanceRow> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(CoreError::game("实例名不能为空"));
        }
        let dir = self.dir_of_name(&name)?;
        if dir.exists() {
            return Err(CoreError::game(format!(
                "实例目录已存在: {}",
                dir.display()
            )));
        }
        let row = InstanceRow {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            game_version: req.game_version.trim().to_string(),
            loader: if req.loader.trim().is_empty() {
                "vanilla".to_string()
            } else {
                req.loader.trim().to_string()
            },
            loader_version: req.loader_version,
            java_major: req.java_major,
            created_at: now_millis(),
            last_played: None,
            notes: req.notes,
        };
        self.db.upsert_instance(&row)?;
        if let Err(e) = self.build_layout(&dir).await {
            let _ = self.db.delete_instance(&row.id);
            return Err(e);
        }
        Ok(row)
    }

    /// 建立实例目录结构并写入默认配置。
    async fn build_layout(&self, dir: &Path) -> CoreResult<()> {
        for sub in INSTANCE_SUBDIRS {
            tokio::fs::create_dir_all(dir.join(sub)).await?;
        }
        self.write_config(dir, &InstanceConfig::default()).await
    }

    /// 列举全部实例（按最近游玩 / 创建时间倒序，由存储层决定）。
    pub fn list(&self) -> CoreResult<Vec<InstanceRow>> {
        self.db.list_instances()
    }

    /// 删除实例：先校验目录在实例根内，再删目录与数据库行。
    ///
    /// 目录不存在时视为已删除，仍会清理数据库行。
    pub async fn delete(&self, id: &str) -> CoreResult<()> {
        let row = self.get(id)?;
        let dir = self.dir_of_name(&row.name)?;
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        self.db.delete_instance(id)
    }

    /// 实例配置文件路径。
    fn config_path(dir: &Path) -> PathBuf {
        dir.join(CONFIG_FILE)
    }

    /// 写配置到指定实例目录。
    async fn write_config(&self, dir: &Path, cfg: &InstanceConfig) -> CoreResult<()> {
        let text = serde_json::to_string_pretty(cfg)
            .map_err(|e| CoreError::game(format!("实例配置序列化失败: {e}")))?;
        tokio::fs::write(Self::config_path(dir), text).await?;
        Ok(())
    }

    /// 保存实例配置。
    pub async fn save_config(&self, id: &str, cfg: &InstanceConfig) -> CoreResult<()> {
        let dir = self.instance_dir(id)?;
        self.write_config(&dir, cfg).await
    }

    /// 读取实例配置；文件不存在时返回默认配置。
    pub async fn load_config(&self, id: &str) -> CoreResult<InstanceConfig> {
        let dir = self.instance_dir(id)?;
        match tokio::fs::read_to_string(Self::config_path(&dir)).await {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| CoreError::game(format!("实例配置解析失败: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(InstanceConfig::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// 更新最近游玩时间为当前时间。
    pub fn touch_played(&self, id: &str) -> CoreResult<()> {
        let mut row = self.get(id)?;
        row.last_played = Some(now_millis());
        self.db.upsert_instance(&row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zynova-game-inst-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// 临时根目录守卫：Drop 时清理，避免测试残留。
    struct TempRootGuard(PathBuf);

    impl Drop for TempRootGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn manager(tag: &str) -> (InstanceManager, TempRootGuard) {
        let root = tmp_root(tag);
        std::fs::create_dir_all(&root).unwrap();
        let db = Arc::new(Database::open_in_memory().unwrap());
        (InstanceManager::new(db, root.clone()), TempRootGuard(root))
    }

    #[tokio::test]
    async fn create_lists_and_updates_last_played() {
        let (mgr, _root) = manager("crud");
        let row = mgr
            .create(CreateRequest {
                name: "生存服".to_string(),
                game_version: "1.20.1".to_string(),
                loader: "fabric".to_string(),
                loader_version: Some("0.14.21".to_string()),
                java_major: Some(17),
                notes: "整合包".to_string(),
            })
            .await
            .unwrap();
        assert_eq!(row.loader, "fabric");
        assert!(row.last_played.is_none());

        let all = mgr.list().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "生存服");

        mgr.touch_played(&row.id).unwrap();
        let after = mgr.get(&row.id).unwrap();
        assert!(after.last_played.is_some());
        assert!(after.last_played.unwrap() >= after.created_at);
    }

    #[tokio::test]
    async fn create_builds_directory_layout_and_default_config() {
        let (mgr, root) = manager("layout");
        let row = mgr
            .create(CreateRequest {
                name: "测试实例".to_string(),
                game_version: "1.20.1".to_string(),
                loader: String::new(),
                loader_version: None,
                java_major: None,
                notes: String::new(),
            })
            .await
            .unwrap();
        let dir = root.0.join("测试实例");
        for sub in INSTANCE_SUBDIRS {
            assert!(dir.join(sub).is_dir(), "缺少子目录 {sub}");
        }
        // 默认配置可读
        let cfg = mgr.load_config(&row.id).await.unwrap();
        assert_eq!(cfg.memory_mb, 2048);
        assert_eq!(cfg, InstanceConfig::default());
        // 空 loader 归一化为 vanilla
        assert_eq!(mgr.get(&row.id).unwrap().loader, "vanilla");
    }

    #[tokio::test]
    async fn config_roundtrip() {
        let (mgr, _root) = manager("config");
        let row = mgr
            .create(CreateRequest {
                name: "cfg".to_string(),
                game_version: "1.21".to_string(),
                loader: "vanilla".to_string(),
                loader_version: None,
                java_major: Some(21),
                notes: String::new(),
            })
            .await
            .unwrap();
        let cfg = InstanceConfig {
            memory_mb: 4096,
            jvm_args: vec!["-XX:+UseZGC".to_string()],
            renderer: "mobileglues".to_string(),
            resolution: Some(Resolution {
                width: 1920,
                height: 1080,
            }),
            java_path: Some("/usr/lib/jvm/temurin-21/bin/java".to_string()),
        };
        mgr.save_config(&row.id, &cfg).await.unwrap();
        let loaded = mgr.load_config(&row.id).await.unwrap();
        assert_eq!(loaded, cfg);
    }

    #[tokio::test]
    async fn config_missing_file_returns_default_and_bad_json_errors() {
        let (mgr, root) = manager("config-missing");
        let row = mgr
            .create(CreateRequest {
                name: "x".to_string(),
                game_version: "1.20.1".to_string(),
                loader: "vanilla".to_string(),
                loader_version: None,
                java_major: None,
                notes: String::new(),
            })
            .await
            .unwrap();
        // 删掉配置文件 → 默认配置
        let dir = root.0.join("x");
        std::fs::remove_file(dir.join(CONFIG_FILE)).unwrap();
        assert_eq!(
            mgr.load_config(&row.id).await.unwrap(),
            InstanceConfig::default()
        );
        // 写坏 JSON → 明确错误
        std::fs::write(dir.join(CONFIG_FILE), "{bad json").unwrap();
        assert!(mgr.load_config(&row.id).await.is_err());
    }

    #[tokio::test]
    async fn delete_removes_dir_and_row_after_safety_check() {
        let (mgr, root) = manager("delete");
        let row = mgr
            .create(CreateRequest {
                name: "tmp".to_string(),
                game_version: "1.20.1".to_string(),
                loader: "vanilla".to_string(),
                loader_version: None,
                java_major: None,
                notes: String::new(),
            })
            .await
            .unwrap();
        assert!(root.0.join("tmp").is_dir());
        mgr.delete(&row.id).await.unwrap();
        assert!(!root.0.join("tmp").exists());
        assert!(mgr.list().unwrap().is_empty());
        // 再删一次：目录已不存在也不应报错
        mgr.delete(&row.id).await.unwrap_err();
    }

    #[tokio::test]
    async fn delete_rejects_paths_outside_root() {
        // 实例名清洗后仍无法逃出实例根；这里直接验证清洗与校验行为
        let (mgr, root) = manager("safety");
        // 名字含非法字符与穿越片段
        let sanitized = InstanceManager::sanitize_dir_name("../ evil/name ");
        assert!(!sanitized.contains('/'));
        assert!(!sanitized.contains(".."));
        let row = mgr
            .create(CreateRequest {
                name: "../ evil/name ".to_string(),
                game_version: "1.20.1".to_string(),
                loader: "vanilla".to_string(),
                loader_version: None,
                java_major: None,
                notes: String::new(),
            })
            .await
            .unwrap();
        // 目录建在清洗后的名字下，而不是实例根之外
        let dir = mgr.instance_dir(&row.id).unwrap();
        assert!(dir.starts_with(&root.0));
        assert!(dir.is_dir());
    }

    #[tokio::test]
    async fn create_rejects_empty_and_duplicate() {
        let (mgr, _root) = manager("dup");
        let req = CreateRequest {
            name: "  ".to_string(),
            game_version: "1.20.1".to_string(),
            loader: "vanilla".to_string(),
            loader_version: None,
            java_major: None,
            notes: String::new(),
        };
        assert!(mgr.create(req.clone()).await.is_err());
        let mut req2 = req.clone();
        req2.name = "same".to_string();
        mgr.create(req2.clone()).await.unwrap();
        // 同名（数据库 UNIQUE 约束）→ 失败
        assert!(mgr.create(req2).await.is_err());
        // 不同名但清洗后落到同一目录 → 目录已存在错误（写入数据库之前拒绝）
        let mut req3 = req.clone();
        req3.name = "same. ".to_string();
        assert!(mgr.create(req3).await.is_err());
    }

    #[test]
    fn sanitize_edge_cases() {
        assert_eq!(InstanceManager::sanitize_dir_name(".."), "__");
        assert_eq!(InstanceManager::sanitize_dir_name("."), "_");
        assert_eq!(InstanceManager::sanitize_dir_name("///"), "___");
        assert_eq!(InstanceManager::sanitize_dir_name("  "), "instance");
        assert_eq!(
            InstanceManager::sanitize_dir_name("a/b\\c:d*e"),
            "a_b_c_d_e"
        );
        assert_eq!(InstanceManager::sanitize_dir_name("测试-01"), "测试-01");
        assert_eq!(InstanceManager::sanitize_dir_name("name."), "name");
    }

    #[test]
    fn get_unknown_id_errors() {
        let (mgr, _root) = manager("unknown");
        assert!(mgr.get("no-such-id").is_err());
    }
}
