// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 库列表解析：有效库过滤、natives 分类器选择、classpath 组装与
//! natives 解包任务清单。
//!
//! - 主构件永远参与 classpath；带 `natives` 的库额外生成解包任务；
//! - natives 分类器在 aarch64 上优先选择 `natives-linux-arm64`
//!   （其次 `natives-linux-aarch64`），若只能退回 32 位的
//!   `natives-linux` 则返回明确错误；
//! - natives 解包使用 `zip` 读取 jar，条目名先取文件名再经
//!   [`zynova_core::safe_path::ensure_within`] 校验，防止路径穿越。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use zynova_core::safe_path::ensure_within;
use zynova_core::{CoreError, CoreResult};
use zynova_download::{Priority, TaskSpec};

use crate::manifest;
use crate::rules::{Features, OsContext};
use crate::version_json::{DownloadArtifact, VersionJson};

/// 解析后的有效库。
#[derive(Debug, Clone)]
pub struct ResolvedLibrary {
    /// maven 坐标（原样保留版本 JSON 的 name）。
    pub name: String,
    /// 主构件相对库根目录的路径（maven 布局）。
    pub path: PathBuf,
    /// 主构件下载地址。
    pub url: String,
    /// 主构件 SHA-1。
    pub sha1: Option<String>,
    /// 主构件大小（字节）。
    pub size: Option<u64>,
    /// natives 选择结果（库不带 `natives` 时为 None）。
    pub native: Option<NativeSelection>,
}

/// 带 natives 库选中的分类器构件。
#[derive(Debug, Clone)]
pub struct NativeSelection {
    /// 选中分类器名（如 `natives-linux-arm64`）。
    pub classifier: String,
    /// 分类器构件相对库根目录的路径。
    pub path: PathBuf,
    /// 分类器构件下载地址。
    pub url: String,
    /// 分类器构件 SHA-1。
    pub sha1: Option<String>,
    /// 分类器构件大小（字节）。
    pub size: Option<u64>,
}

/// 一个 natives 解包任务：把 jar 里的 `*.so` 解到 natives 目录。
#[derive(Debug, Clone)]
pub struct NativeExtractTask {
    /// 所属库的 maven 坐标。
    pub library: String,
    /// natives jar 的绝对路径（库根目录 + 相对路径）。
    pub jar: PathBuf,
    /// 解包目标目录（实例 natives 目录）。
    pub dest_dir: PathBuf,
}

/// 把 maven 坐标转成相对库根目录的 jar 路径字符串。
///
/// `classifier` 为 None 且坐标自带第四段（如 `g:a:v:natives-linux`）时
/// 使用坐标里的分类器。
fn maven_rel_str(name: &str, classifier: Option<&str>) -> CoreResult<String> {
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return Err(CoreError::game(format!("非法的 maven 坐标: {name}")));
    }
    let group = parts[0].replace('.', "/");
    let (artifact, version) = (parts[1], parts[2]);
    let classifier = match classifier {
        Some(c) if !c.is_empty() => Some(c.to_string()),
        _ => parts.get(3).map(|s| s.to_string()),
    };
    let tail = match classifier {
        Some(c) => format!("{artifact}-{version}-{c}.jar"),
        None => format!("{artifact}-{version}.jar"),
    };
    Ok(format!("{group}/{artifact}/{version}/{tail}"))
}

/// 把 maven 坐标转成相对库根目录的 jar 路径。
pub fn maven_path(name: &str, classifier: Option<&str>) -> CoreResult<PathBuf> {
    Ok(PathBuf::from(maven_rel_str(name, classifier)?))
}

/// 由库源根地址 + 相对路径拼出下载地址（相对路径统一用 `/` 分隔）。
fn maven_url(base: Option<&str>, rel_path: &str) -> String {
    let base = match base {
        Some(b) if !b.trim().is_empty() => b.trim(),
        _ => manifest::OFFICIAL_LIBRARIES_BASE,
    };
    let base = if base.ends_with('/') {
        base.to_string()
    } else {
        format!("{base}/")
    };
    format!("{base}{}", rel_path.replace('\\', "/"))
}

/// 过滤并解析版本的全部有效库。
///
/// - 规则不允许的库直接跳过；
/// - 下载信息缺失时按 maven 坐标推导路径与地址；
/// - 带 `natives` 的库会做分类器选择（失败返回明确错误）。
pub fn resolve_libraries(
    version: &VersionJson,
    os: &OsContext,
    features: &Features,
) -> CoreResult<Vec<ResolvedLibrary>> {
    let mut out = Vec::new();
    for lib in &version.libraries {
        if !crate::rules::evaluate(&lib.rules, os, features) {
            continue;
        }
        let artifact = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref());
        // 主构件路径与地址
        let path = match artifact.and_then(|a| a.path.as_deref()) {
            Some(p) => PathBuf::from(p),
            None => maven_path(&lib.name, None)?,
        };
        let url = match artifact.map(|a| a.url.as_str()) {
            Some(u) if !u.trim().is_empty() => u.to_string(),
            _ => maven_url(lib.url.as_deref(), &path.display().to_string()),
        };
        // natives 分类器选择。
        // Android arm64 上很多版本的官方 JSON 只给 32 位 natives；此时跳过该库的
        // natives（启动引擎会自带 arm64 版 LWJGL），不再让整个安装失败。
        let native = match &lib.natives {
            Some(map) => {
                let classifiers = lib.downloads.as_ref().and_then(|d| d.classifiers.as_ref());
                match pick_native_classifier(&lib.name, map, classifiers, os) {
                    Ok(classifier) => {
                        let artifact = classifiers.and_then(|c| c.get(&classifier));
                        let path = match artifact.and_then(|a| a.path.as_deref()) {
                            Some(p) => PathBuf::from(p),
                            None => maven_path(&lib.name, Some(&classifier))?,
                        };
                        let url = match artifact.map(|a| a.url.as_str()) {
                            Some(u) if !u.trim().is_empty() => u.to_string(),
                            _ => maven_url(lib.url.as_deref(), &path.display().to_string()),
                        };
                        Some(NativeSelection {
                            classifier,
                            path,
                            url,
                            sha1: artifact.and_then(|a| a.sha1.clone()),
                            size: artifact.and_then(|a| a.size),
                        })
                    }
                    Err(e) if cfg!(target_os = "android") => {
                        tracing::warn!(library = %lib.name, "跳过不兼容的 natives: {e}");
                        None
                    }
                    Err(e) => return Err(e),
                }
            }
            None => None,
        };
        out.push(ResolvedLibrary {
            name: lib.name.clone(),
            path,
            url,
            sha1: artifact.and_then(|a| a.sha1.clone()),
            size: artifact.and_then(|a| a.size),
            native,
        });
    }
    Ok(out)
}

/// natives 分类器选择。
///
/// - aarch64：优先 `natives-linux-arm64` / `natives-linux-aarch64`；
///   只能退回 32 位 `natives-linux` 时返回明确错误；
/// - 其余架构：使用 natives 映射声明的分类器（替换 `${arch}` 占位符）。
fn pick_native_classifier(
    lib_name: &str,
    declared: &BTreeMap<String, String>,
    classifiers: Option<&BTreeMap<String, DownloadArtifact>>,
    os: &OsContext,
) -> CoreResult<String> {
    let declared_raw = declared.get(os.name.as_str()).ok_or_else(|| {
        CoreError::game(format!("库 {lib_name} 未声明 {} 平台的 natives", os.name))
    })?;
    let declared = declared_raw.replace("${arch}", &os.arch);
    // classifiers 缺失（老版本 JSON）时以声明值为准
    let available = |c: &str| classifiers.map(|cl| cl.contains_key(c)).unwrap_or(true);

    if os.arch == "aarch64" {
        for cand in ["natives-linux-arm64", "natives-linux-aarch64"] {
            if cand != declared && classifiers.is_none() {
                continue; // 无 classifiers 时只认声明值
            }
            if available(cand) {
                return Ok(cand.to_string());
            }
        }
        if declared == "natives-linux" {
            return Err(CoreError::game(format!(
                "库 {lib_name} 只提供 32 位 linux natives（natives-linux），\
                 无法在 aarch64 设备上运行；请更换版本或补齐 arm64 natives 库"
            )));
        }
    }
    if available(&declared) {
        return Ok(declared);
    }
    Err(CoreError::game(format!(
        "库 {lib_name} 没有可用的 {} natives 分类器（声明: {declared}）",
        os.name
    )))
}

/// 组装 classpath 条目（保持版本 JSON 的库顺序；不含客户端 jar，
/// 由调用方追加）。
pub fn classpath_entries(resolved: &[ResolvedLibrary], libraries_dir: &Path) -> Vec<PathBuf> {
    resolved
        .iter()
        .map(|l| libraries_dir.join(&l.path))
        .collect()
}

/// 为有效库生成下载任务（含 natives 分类器构件，地址按需走 BMCLAPI）。
pub fn library_tasks(
    resolved: &[ResolvedLibrary],
    libraries_dir: &Path,
    use_mirror: bool,
) -> Vec<TaskSpec> {
    let mut tasks = Vec::new();
    for lib in resolved {
        let mut spec = TaskSpec::new(
            format!("library {}", lib.name),
            manifest::mirror_url(&lib.url, use_mirror),
            libraries_dir.join(&lib.path),
        )
        .with_priority(Priority::High)
        .with_tag("mc-libraries");
        if let Some(sha1) = &lib.sha1 {
            spec = spec.with_sha1(sha1.clone());
        }
        if let Some(size) = lib.size {
            if size > 0 {
                spec = spec.with_size(size);
            }
        }
        tasks.push(spec);
        if let Some(n) = &lib.native {
            let mut spec = TaskSpec::new(
                format!("natives {} ({})", lib.name, n.classifier),
                manifest::mirror_url(&n.url, use_mirror),
                libraries_dir.join(&n.path),
            )
            .with_priority(Priority::High)
            .with_tag("mc-natives");
            if let Some(sha1) = &n.sha1 {
                spec = spec.with_sha1(sha1.clone());
            }
            if let Some(size) = n.size {
                if size > 0 {
                    spec = spec.with_size(size);
                }
            }
            tasks.push(spec);
        }
    }
    tasks
}

/// 生成 natives 解包任务清单（先下载 jar，再解 `*.so`）。
pub fn native_extract_tasks(
    resolved: &[ResolvedLibrary],
    libraries_dir: &Path,
    natives_dir: &Path,
) -> Vec<NativeExtractTask> {
    resolved
        .iter()
        .filter_map(|l| {
            l.native.as_ref().map(|n| NativeExtractTask {
                library: l.name.clone(),
                jar: libraries_dir.join(&n.path),
                dest_dir: natives_dir.to_path_buf(),
            })
        })
        .collect()
}

/// 把 natives jar 中的 `*.so` 解包到 `dest_dir`。
///
/// 安全措施：条目名先取文件名（拍平目录、去除任何 `../`），再经
/// [`ensure_within`] 校验落盘路径在 `dest_dir` 之内。
/// 返回实际解出的文件列表。
pub fn extract_natives(jar: &Path, dest_dir: &Path) -> CoreResult<Vec<PathBuf>> {
    let file = std::fs::File::open(jar)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| CoreError::game(format!("读取 natives jar 失败: {e}")))?;
    std::fs::create_dir_all(dest_dir)?;
    let mut extracted = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::game(format!("读取 natives 条目失败: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        if !name.to_ascii_lowercase().ends_with(".so") {
            continue;
        }
        let file_name = Path::new(&name)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| CoreError::game(format!("natives 条目名非法: {name}")))?;
        let target = ensure_within(dest_dir, Path::new(file_name))?;
        // 已解出且大小一致的文件直接复用（启动时不必重复重写全部 natives）。
        if let Ok(meta) = std::fs::metadata(&target) {
            if meta.len() == entry.size() {
                extracted.push(target);
                continue;
            }
        }
        let mut out = std::fs::File::create(&target)?;
        std::io::copy(&mut entry, &mut out)?;
        extracted.push(target);
    }
    Ok(extracted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::OsContext;
    use crate::test_fixtures;
    use crate::version_json::parse_version_json;

    fn features() -> Features {
        Features::new()
    }

    fn minimal_natives_version() -> VersionJson {
        parse_version_json(
            r#"{
                "id": "natives-test",
                "mainClass": "M",
                "libraries": [
                    {"name": "com.mojang:logging:1.1.1",
                     "downloads": {"artifact": {"path": "com/mojang/logging/1.1.1/logging-1.1.1.jar",
                                                "url": "https://libraries.minecraft.net/com/mojang/logging/1.1.1/logging-1.1.1.jar",
                                                "sha1": "aaa", "size": 100}}},
                    {"name": "org.lwjgl:lwjgl:3.3.1",
                     "natives": {"linux": "natives-linux"},
                     "downloads": {
                        "artifact": {"path": "org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1.jar",
                                     "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1.jar",
                                     "sha1": "bbb", "size": 700},
                        "classifiers": {
                            "natives-linux": {"path": "org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux.jar",
                                              "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux.jar",
                                              "sha1": "ccc", "size": 800},
                            "natives-linux-arm64": {"path": "org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux-arm64.jar",
                                                    "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux-arm64.jar",
                                                    "sha1": "ddd", "size": 810}}}}
                ]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn resolve_filters_by_rules_and_keeps_order() {
        let v = parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        let os = OsContext::new("linux", "x86_64");
        let libs = resolve_libraries(&v, &os, &features()).unwrap();
        // fabric-loader 带 disallow-linux 规则 → 被过滤；其余 3 个保留，顺序不变
        let names: Vec<&str> = libs.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "com.mojang:logging:1.1.1",
                "org.lwjgl:lwjgl:3.3.1",
                "com.example.only32:lib:1.0"
            ]
        );
    }

    #[test]
    fn classpath_order_follows_library_order() {
        let v = parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        let os = OsContext::new("linux", "x86_64");
        let libs = resolve_libraries(&v, &os, &features()).unwrap();
        let dir = PathBuf::from("/data/zynova/games/libraries");
        let cp = classpath_entries(&libs, &dir);
        assert_eq!(
            cp,
            vec![
                dir.join("com/mojang/logging/1.1.1/logging-1.1.1.jar"),
                dir.join("org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1.jar"),
                dir.join("com/example/only32/lib/1.0/lib-1.0.jar"),
            ]
        );
    }

    #[test]
    fn natives_arm64_preferred_on_aarch64() {
        let v = minimal_natives_version();
        let libs = resolve_libraries(&v, &OsContext::new("linux", "aarch64"), &features()).unwrap();
        let lwjgl = libs.iter().find(|l| l.name.contains("lwjgl")).unwrap();
        let native = lwjgl.native.as_ref().unwrap();
        assert_eq!(native.classifier, "natives-linux-arm64");
        assert_eq!(
            native.path,
            PathBuf::from("org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux-arm64.jar")
        );
        // 主构件仍参与 classpath
        assert_eq!(
            lwjgl.path,
            PathBuf::from("org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1.jar")
        );
        // x86_64 用基础分类器
        let libs = resolve_libraries(&v, &OsContext::new("linux", "x86_64"), &features()).unwrap();
        let lwjgl = libs.iter().find(|l| l.name.contains("lwjgl")).unwrap();
        assert_eq!(lwjgl.native.as_ref().unwrap().classifier, "natives-linux");
    }

    #[test]
    fn natives_32bit_fallback_errors_clearly_on_aarch64() {
        // 完整 fixture 的 only32 库只有 natives-linux 分类器
        let v = parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        let err =
            resolve_libraries(&v, &OsContext::new("linux", "aarch64"), &features()).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("32 位"), "应给出明确的 32 位错误: {msg}");
        assert!(msg.contains("aarch64"));
    }

    #[test]
    fn maven_coordinates_fallback_when_downloads_missing() {
        let v = parse_version_json(
            r#"{"id":"t","mainClass":"M","libraries":[
                {"name":"com.google.guava:guava:32.1.2-jre",
                 "url":"https://libraries.minecraft.net/"},
                {"name":"org.example:lib:1.0:natives-linux"}
            ]}"#,
        )
        .unwrap();
        let libs = resolve_libraries(&v, &OsContext::new("linux", "x86_64"), &features()).unwrap();
        assert_eq!(
            libs[0].path,
            PathBuf::from("com/google/guava/guava/32.1.2-jre/guava-32.1.2-jre.jar")
        );
        assert_eq!(
            libs[0].url,
            "https://libraries.minecraft.net/com/google/guava/guava/32.1.2-jre/guava-32.1.2-jre.jar"
        );
        assert_eq!(
            libs[1].path,
            PathBuf::from("org/example/lib/1.0/lib-1.0-natives-linux.jar")
        );
        assert_eq!(
            maven_path("bad-coordinates", None).unwrap_err().to_string(),
            "游戏管理错误: 非法的 maven 坐标: bad-coordinates"
        );
    }

    #[test]
    fn library_tasks_include_natives_and_mirror_rewrite() {
        let v = minimal_natives_version();
        let libs = resolve_libraries(&v, &OsContext::new("linux", "aarch64"), &features()).unwrap();
        let tasks = library_tasks(&libs, Path::new("/libs"), true);
        // 2 个库 → 主构件 + lwjgl natives = 3 个任务
        assert_eq!(tasks.len(), 3);
        assert!(tasks
            .iter()
            .all(|t| t.sources[0].starts_with(manifest::BMCLAPI_BASE)));
        assert!(tasks
            .iter()
            .any(|t| t.name.starts_with("natives org.lwjgl")));
        assert!(tasks.iter().all(|t| t.sha1.is_some()));
        // 不走镜像时保持官方地址
        let tasks = library_tasks(&libs, Path::new("/libs"), false);
        assert!(tasks[0].sources[0].starts_with("https://libraries.minecraft.net/"));
    }

    #[test]
    fn native_extract_tasks_point_at_jar_and_dest() {
        let v = minimal_natives_version();
        let libs = resolve_libraries(&v, &OsContext::new("linux", "aarch64"), &features()).unwrap();
        let tasks = native_extract_tasks(
            &libs,
            Path::new("/libs"),
            Path::new("/instances/test/natives"),
        );
        assert_eq!(tasks.len(), 1);
        assert_eq!(
            tasks[0].jar,
            PathBuf::from("/libs/org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux-arm64.jar")
        );
        assert_eq!(tasks[0].dest_dir, PathBuf::from("/instances/test/natives"));
    }

    #[test]
    fn extract_natives_extracts_so_files_only_within_dest() {
        let tmp = std::env::temp_dir().join(format!("zynova-game-natives-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let natives_dir = tmp.join("natives");
        std::fs::create_dir_all(&natives_dir).unwrap();
        let jar = tmp.join("libnative.jar");
        {
            let file = std::fs::File::create(&jar).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            use std::io::Write;
            writer.start_file("libnative.so", options).unwrap();
            writer.write_all(b"NATIVE").unwrap();
            writer.start_file("META-INF/MANIFEST.MF", options).unwrap();
            writer.write_all(b"manifest").unwrap();
            // 嵌套子目录条目：解包时应拍平文件名并留在 natives 目录内
            //（提取逻辑对条目名先取 file_name 再过 ensure_within，
            //  即便条目名带 `../` 也无法写出目录外）
            writer
                .start_file("dir/nested/libnested.so", options)
                .unwrap();
            writer.write_all(b"nested").unwrap();
            writer.finish().unwrap();
        }
        let out = extract_natives(&jar, &natives_dir).unwrap();
        let mut names: Vec<String> = out
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["libnative.so", "libnested.so"]);
        // 全部落在 natives 目录内；非 .so 条目（MANIFEST）未被解出
        assert!(natives_dir.join("libnative.so").is_file());
        assert!(natives_dir.join("libnested.so").is_file());
        assert!(!natives_dir.join("META-INF").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
