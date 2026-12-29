// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 依赖解析：把版本列表（真实拉取或 fixture 模拟皆可）按 `required` 依赖
//! 展开成扁平下载清单。
//!
//! - 以 `project_id` 为节点维护 `visited` 集合，环依赖不会死循环、不会重复下载；
//! - 只展开 `DependencyType::Required`；可选依赖不装，不兼容依赖由上层处理；
//! - 必需依赖在版本池中找不到时报错（调用方应先补拉该项目的版本列表）。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use serde::Serialize;
use zynova_core::safe_path;
use zynova_core::{CoreError, CoreResult};
use zynova_download::TaskSpec;

use crate::modrinth::{DependencyType, Version, VersionFile};

/// 解析后的单个待下载文件。
#[derive(Debug, Clone, Serialize)]
pub struct ResolvedFile {
    /// 所属项目 ID。
    pub project_id: String,
    /// 所属版本 ID。
    pub version_id: String,
    /// 文件名。
    pub filename: String,
    /// 下载地址。
    pub url: String,
    /// 文件大小（字节）。
    pub size: u64,
    /// SHA-1（缺失时下载任务不带哈希校验）。
    pub sha1: Option<String>,
}

impl ResolvedFile {
    /// 转成下载任务：落盘到 `dest_dir/<filename>`，带分组标签。
    ///
    /// 文件名经过路径安全校验，包含 `..` 等穿越片段的非法名直接报错。
    pub fn to_task(&self, dest_dir: &Path, tag: &str) -> CoreResult<TaskSpec> {
        let dest = safe_path::ensure_within(dest_dir, Path::new(&self.filename))
            .map_err(|e| CoreError::game(format!("依赖文件名不安全 `{}`: {e}", self.filename)))?;
        let mut task = TaskSpec::new(self.filename.clone(), self.url.clone(), dest).with_tag(tag);
        if let Some(sha1) = &self.sha1 {
            task = task.with_sha1(sha1.clone());
        }
        if self.size > 0 {
            task = task.with_size(self.size);
        }
        Ok(task)
    }
}

/// 展开必需依赖，返回扁平下载清单（含每个文件的 SHA-1）。
///
/// - `root` 是用户选中的版本，其自身的主文件也进入清单；
/// - `pool` 是候选版本池（按 `project_id` 索引，同项目多版本取第一个）；
/// - 展开顺序为广度优先：根文件在前，依赖按层追加；
/// - 环依赖由 `visited` 集合阻断（A→B→C→A 只下载 A、B、C 各一次）。
pub fn resolve_required(root: &Version, pool: &[Version]) -> CoreResult<Vec<ResolvedFile>> {
    let mut by_project: HashMap<&str, &Version> = HashMap::new();
    for version in pool {
        by_project
            .entry(version.project_id.as_str())
            .or_insert(version);
    }

    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<&Version> = VecDeque::new();
    visited.insert(root.project_id.clone());
    queue.push_back(root);

    let mut files = Vec::new();
    while let Some(version) = queue.pop_front() {
        let file = version.primary_file().ok_or_else(|| {
            CoreError::game(format!("版本 `{}` 没有可用文件", version.version_number))
        })?;
        files.push(file_entry(version, file));

        for dep in &version.dependencies {
            if dep.dependency_type != DependencyType::Required {
                continue;
            }
            let Some(project_id) = dep.project_id.as_deref() else {
                tracing::warn!(version_id = %version.id, "必需依赖缺少 project_id，无法解析，已跳过");
                continue;
            };
            // 已在访问集合中（含环回边）直接跳过
            if !visited.insert(project_id.to_string()) {
                continue;
            }
            let dep_version = by_project.get(project_id).copied().ok_or_else(|| {
                CoreError::game(format!("缺少必需依赖 `{project_id}` 的版本数据，无法解析"))
            })?;
            queue.push_back(dep_version);
        }
    }
    Ok(files)
}

/// 由版本与其主文件构造清单条目。
fn file_entry(version: &Version, file: &VersionFile) -> ResolvedFile {
    ResolvedFile {
        project_id: version.project_id.clone(),
        version_id: version.id.clone(),
        filename: file.filename.clone(),
        url: file.url.clone(),
        size: file.size,
        sha1: file.hashes.sha1.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modrinth::{Dependency, FileHashes};

    /// 构造测试版本：单主文件，依赖以 `(project_id, 类型)` 列表描述。
    fn version(id: &str, project_id: &str, deps: &[(&str, DependencyType)]) -> Version {
        Version {
            id: id.to_string(),
            project_id: project_id.to_string(),
            version_number: format!("{id}-num"),
            version_type: "release".to_string(),
            game_versions: vec!["1.20.1".to_string()],
            loaders: vec!["fabric".to_string()],
            files: vec![VersionFile {
                url: format!("https://cdn.modrinth.com/{id}.jar"),
                filename: format!("{id}.jar"),
                size: 10,
                hashes: FileHashes {
                    sha1: Some(format!("sha1-{id}")),
                    sha512: None,
                },
                primary: true,
            }],
            dependencies: deps
                .iter()
                .map(|(pid, ty)| Dependency {
                    project_id: Some((*pid).to_string()),
                    version_id: None,
                    dependency_type: *ty,
                })
                .collect(),
        }
    }

    #[test]
    fn expands_required_and_dedupes_diamond() {
        // 菱形：A -> B, C；B -> D；C -> D（D 只下载一次）
        let a = version(
            "vA",
            "proj-a",
            &[
                ("proj-b", DependencyType::Required),
                ("proj-c", DependencyType::Required),
            ],
        );
        let b = version("vB", "proj-b", &[("proj-d", DependencyType::Required)]);
        let c = version("vC", "proj-c", &[("proj-d", DependencyType::Required)]);
        let d = version("vD", "proj-d", &[]);
        let pool = vec![b, c, d];
        let files = resolve_required(&a, &pool).unwrap();
        let names: Vec<&str> = files.iter().map(|f| f.filename.as_str()).collect();
        assert_eq!(names, vec!["vA.jar", "vB.jar", "vC.jar", "vD.jar"]);
        assert_eq!(files[0].sha1.as_deref(), Some("sha1-vA"));
        assert_eq!(files[3].project_id, "proj-d");
    }

    #[test]
    fn cycle_does_not_loop() {
        // 环：A -> B -> C -> A
        let a = version("vA", "proj-a", &[("proj-b", DependencyType::Required)]);
        let b = version("vB", "proj-b", &[("proj-c", DependencyType::Required)]);
        let c = version("vC", "proj-c", &[("proj-a", DependencyType::Required)]);
        let pool = vec![b, c];
        let files = resolve_required(&a, &pool).unwrap();
        assert_eq!(files.len(), 3);
        let names: Vec<&str> = files.iter().map(|f| f.filename.as_str()).collect();
        assert_eq!(names, vec!["vA.jar", "vB.jar", "vC.jar"]);
    }

    #[test]
    fn optional_dependencies_are_not_installed() {
        let a = version(
            "vA",
            "proj-a",
            &[
                ("proj-b", DependencyType::Required),
                ("proj-e", DependencyType::Optional),
                ("proj-f", DependencyType::Incompatible),
            ],
        );
        let b = version("vB", "proj-b", &[]);
        let e = version("vE", "proj-e", &[]);
        let pool = vec![b, e];
        let files = resolve_required(&a, &pool).unwrap();
        let names: Vec<&str> = files.iter().map(|f| f.filename.as_str()).collect();
        assert_eq!(names, vec!["vA.jar", "vB.jar"]);
    }

    #[test]
    fn missing_required_dependency_errors() {
        let a = version("vA", "proj-a", &[("proj-x", DependencyType::Required)]);
        let err = resolve_required(&a, &[]).unwrap_err();
        assert!(err.to_string().contains("proj-x"), "got: {err}");
    }

    #[test]
    fn resolved_file_task_checks_path_safety() {
        let a = version("vA", "proj-a", &[]);
        let files = resolve_required(&a, &[]).unwrap();
        let base = Path::new("/data/instances/demo/.minecraft/mods");
        let ok = files[0].to_task(base, "deps").unwrap();
        assert_eq!(ok.tag.as_deref(), Some("deps"));
        assert_eq!(ok.sha1.as_deref(), Some("sha1-vA"));
        assert_eq!(ok.expected_size, Some(10));
        assert!(ok.dest.starts_with(base));

        // 非法文件名拒绝落盘
        let mut evil = version("vE", "proj-e", &[]);
        evil.files[0].filename = "../evil.jar".to_string();
        let files = resolve_required(&evil, &[]).unwrap();
        assert!(files[0].to_task(base, "deps").is_err());
    }
}
