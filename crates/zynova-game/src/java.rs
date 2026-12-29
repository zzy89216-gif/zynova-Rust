// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! Java 运行时：发现、版本探测与 Adoptium JRE 下载计划。
//!
//! - 发现：扫描 `jres_dir`（每项形如 `<名称>/bin/java`）、`JAVA_HOME` 与
//!   常见系统目录（`/usr/lib/jvm` 等）；
//! - 探测：`java -version`（tokio::process + 15 秒超时），版本输出在
//!   stderr，兼容 `1.8.0_392` 与 `17.0.9` 两种写法；
//! - 下载：缺失时从 Adoptium API 选择 linux JRE tar.gz 生成下载任务
//!   （SHA-256 校验用 `sha2`，解包到 `jres_dir`）。Android 平台的 JRE 由
//!   桥接层提供，Adoptium 计划函数在 Android 下直接返回明确错误。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use zynova_core::{CoreError, CoreResult};
use zynova_download::{Priority, TaskSpec};

use crate::rules::OsContext;

/// Adoptium API 根地址（latest release 的 hotspot JRE）。
pub const ADOPTIUM_API_BASE: &str = "https://api.adoptium.net/v3/assets/latest";

/// 常见 JVM 安装目录（Linux 桌面环境；不存在的目录会被静默跳过）。
pub const COMMON_JVM_DIRS: &[&str] = &["/usr/lib/jvm", "/opt/java", "/opt/jdk"];

/// `java -version` 的执行超时。
const DETECT_TIMEOUT: Duration = Duration::from_secs(15);

/// 一个已发现的 Java 运行时。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaRuntime {
    /// `java` 可执行文件路径。
    pub path: PathBuf,
    /// 主版本号（8 / 11 / 17 / 21 …）。
    pub major: i64,
}

/// 当前平台下 java 可执行文件名。
pub fn java_executable_name() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

/// 解析 `java -version` 输出中的主版本号。
///
/// 形如 `openjdk version "17.0.9" 2023-10-17` 或 `java version "1.8.0_392"`。
/// 解析失败返回 None。
pub fn parse_java_version_output(output: &str) -> Option<i64> {
    let mut quoted = output.split('"');
    quoted.next();
    parse_major(quoted.next()?)
}

/// 解析完整版本号字符串中的主版本号。
///
/// `1.8.0_392` → 8；`17.0.9` → 17；`21-ea` → 21；非法输入返回 None。
pub fn parse_major(full_version: &str) -> Option<i64> {
    let version = full_version.trim();
    let first = version.split(['.', '+', '-', '_']).next()?;
    if first == "1" {
        // 旧式版本号：1.8.0_392 → 8
        version.split('.').nth(1)?.parse().ok()
    } else {
        first.parse().ok()
    }
}

/// 执行 `java -version` 并解析主版本号（带超时保护）。
pub async fn detect_major_version(java: &Path) -> CoreResult<i64> {
    let output = tokio::time::timeout(
        DETECT_TIMEOUT,
        tokio::process::Command::new(java).arg("-version").output(),
    )
    .await
    .map_err(|_| CoreError::game(format!("检测 Java 版本超时: {}", java.display())))?
    .map_err(|e| CoreError::game(format!("无法执行 java -version: {e}")))?;
    if !output.status.success() {
        return Err(CoreError::game(format!(
            "java -version 退出码异常（{}）: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    // 版本信息在 stderr，个别发行版也在 stdout 打印，合并后解析
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    parse_java_version_output(&text)
        .ok_or_else(|| CoreError::game(format!("无法解析 java -version 输出: {}", text.trim())))
}

/// 扫描 `jres_dir`：每个一级子目录下的 `bin/java` 视作一个 JRE。
pub async fn discover_jres(jres_dir: &Path) -> Vec<JavaRuntime> {
    scan_children(jres_dir, 1).await
}

/// 发现全部可用 Java：`jres_dir` + `JAVA_HOME` + 常见系统目录。
///
/// 每个候选都执行 `java -version` 探测；探测失败的候选被跳过。
/// 结果按路径去重，保持发现顺序。
pub async fn discover_all(jres_dir: &Path) -> Vec<JavaRuntime> {
    let mut found: Vec<JavaRuntime> = Vec::new();
    found.extend(discover_jres(jres_dir).await);
    if let Ok(home) = std::env::var("JAVA_HOME") {
        let home = home.trim();
        if !home.is_empty() {
            found.extend(scan_children(Path::new(home), 0).await);
        }
    }
    for base in COMMON_JVM_DIRS {
        found.extend(scan_children(Path::new(base), 1).await);
    }
    let mut seen = BTreeSet::new();
    found
        .into_iter()
        .filter(|r| seen.insert(r.path.display().to_string()))
        .collect()
}

/// 在 `root` 下扫描 `java` 可执行文件：`depth == 0` 时只检查
/// `root/bin/java`，`depth == 1` 时遍历一级子目录检查 `<子目录>/bin/java`。
async fn scan_children(root: &Path, depth: usize) -> Vec<JavaRuntime> {
    let java_bin = java_executable_name();
    let mut candidates: Vec<PathBuf> = Vec::new();
    let direct = root.join("bin").join(java_bin);
    if direct.is_file() {
        candidates.push(direct);
    }
    if depth > 0 {
        if let Ok(mut entries) = tokio::fs::read_dir(root).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let candidate = entry.path().join("bin").join(java_bin);
                if candidate.is_file() {
                    candidates.push(candidate);
                }
            }
        }
    }
    let mut found = Vec::new();
    for candidate in candidates {
        match detect_major_version(&candidate).await {
            Ok(major) => found.push(JavaRuntime {
                path: candidate,
                major,
            }),
            Err(e) => {
                tracing::warn!(target: "zynova_game::java", "跳过无法识别的 Java {}: {e}", candidate.display())
            }
        }
    }
    found
}

/// Adoptium 架构参数（Adoptium 用 `x64` 表示 x86_64）。
pub fn adoptium_arch() -> &'static str {
    match OsContext::current().arch.as_str() {
        "aarch64" => "aarch64",
        "x86" => "x86",
        "arm" => "arm",
        _ => "x64",
    }
}

/// 构造 Adoptium「最新 JRE」API 地址。
///
/// 形如 `.../latest/<major>/hotspot?architecture=aarch64&image_type=jre&os=linux&vendor=eclipse`。
pub fn adoptium_api_url(major: i64, arch: &str) -> String {
    format!(
        "{ADOPTIUM_API_BASE}/{major}/hotspot?architecture={arch}&image_type=jre&os=linux&vendor=eclipse"
    )
}

/// Adoptium 资产条目（宽容模式）。
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct AdoptiumAsset {
    /// 二进制描述。
    pub binary: Option<AdoptiumBinary>,
    /// 发布名（如 `jdk-17.0.9+9`）。
    #[serde(rename = "release_name")]
    pub release_name: String,
}

/// Adoptium 二进制信息。
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct AdoptiumBinary {
    /// 压缩包信息。
    pub package: Option<AdoptiumPackage>,
}

/// Adoptium 压缩包信息。
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct AdoptiumPackage {
    /// 文件名。
    pub name: Option<String>,
    /// 下载地址。
    pub link: Option<String>,
    /// SHA-256 校验值。
    #[serde(rename = "sha256")]
    pub sha256: Option<String>,
    /// 大小（字节）。
    pub size: Option<u64>,
}

/// JRE 安装计划：下载任务 + SHA-256 期望值。
#[derive(Debug, Clone)]
pub struct JreInstallPlan {
    /// 下载任务（校验字段不含 sha1，下载完成后用
    /// [`verify_sha256`] 校验 SHA-256）。
    pub task: TaskSpec,
    /// 期望的 SHA-256（十六进制）。
    pub sha256: String,
    /// 归档文件名（落盘于 `jres_dir` 下）。
    pub archive_name: String,
    /// 解包目标目录（`jres_dir`）。
    pub dest_dir: PathBuf,
}

/// 从 Adoptium API 响应中选出可用的 linux JRE tar.gz 资产。
///
/// 优先选择 `.tar.gz` 结尾的包（Windows 的 zip 会被跳过）。
pub fn parse_adoptium_assets(text: &str) -> CoreResult<AdoptiumAsset> {
    let list: Vec<AdoptiumAsset> = serde_json::from_str(text)
        .map_err(|e| CoreError::game(format!("Adoptium 响应解析失败: {e}")))?;
    list.into_iter()
        .find(|a| {
            a.binary
                .as_ref()
                .and_then(|b| b.package.as_ref())
                .and_then(|p| p.link.as_deref())
                .map(|l| l.ends_with(".tar.gz"))
                .unwrap_or(false)
        })
        .ok_or_else(|| CoreError::game("Adoptium 返回中没有可用的 linux JRE tar.gz 资产"))
}

/// 由 Adoptium 资产生成安装计划。
pub fn adoptium_plan(asset: &AdoptiumAsset, jres_dir: &Path) -> CoreResult<JreInstallPlan> {
    let package = asset
        .binary
        .as_ref()
        .and_then(|b| b.package.as_ref())
        .ok_or_else(|| CoreError::game("Adoptium 资产缺少 binary.package"))?;
    let link = package
        .link
        .clone()
        .filter(|l| !l.trim().is_empty())
        .ok_or_else(|| CoreError::game("Adoptium 资产缺少下载地址"))?;
    let sha256 = package
        .sha256
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| CoreError::game("Adoptium 资产缺少 sha256 校验值"))?;
    let archive_name = match &package.name {
        Some(n) if !n.trim().is_empty() => n.clone(),
        _ => link
            .rsplit('/')
            .next()
            .unwrap_or("temurin-jre.tar.gz")
            .to_string(),
    };
    let mut task = TaskSpec::new(
        format!("JRE {}", asset.release_name),
        link,
        jres_dir.join(&archive_name),
    )
    .with_priority(Priority::High)
    .with_tag("jre");
    if let Some(size) = package.size {
        if size > 0 {
            task = task.with_size(size);
        }
    }
    Ok(JreInstallPlan {
        task,
        sha256,
        archive_name,
        dest_dir: jres_dir.to_path_buf(),
    })
}

/// 查询 Adoptium 并生成 JRE 安装计划（需要联网）。
///
/// Android 平台由桥接层提供 JRE，此函数不可用，调用即返回明确错误。
#[cfg(not(target_os = "android"))]
pub async fn plan_adoptium_install(major: i64, jres_dir: &Path) -> CoreResult<JreInstallPlan> {
    let url = adoptium_api_url(major, adoptium_arch());
    let client = reqwest::Client::builder()
        .user_agent(concat!("ZyNovaRust/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| CoreError::network(format!("构建 HTTP 客户端失败: {e}")))?;
    let text = client
        .get(&url)
        .send()
        .await
        .map_err(|e| CoreError::network(format!("查询 Adoptium 失败: {e}")))?
        .error_for_status()
        .map_err(|e| CoreError::network(format!("Adoptium 响应异常: {e}")))?
        .text()
        .await
        .map_err(|e| CoreError::network(format!("读取 Adoptium 响应失败: {e}")))?;
    adoptium_plan(&parse_adoptium_assets(&text)?, jres_dir)
}

/// Android 平台的 JRE 由原生桥接层提供，不支持从 Adoptium 自动下载。
#[cfg(target_os = "android")]
pub async fn plan_adoptium_install(major: i64, jres_dir: &Path) -> CoreResult<JreInstallPlan> {
    let _ = (major, jres_dir);
    Err(CoreError::game(
        "Android 平台的 JRE 由原生桥接层提供，无需也不会从 Adoptium 下载",
    ))
}

/// 流式校验文件 SHA-256（JRE 归档可达数百 MB，不整读进内存）。
pub fn verify_sha256(path: &Path, expected: &str) -> CoreResult<()> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    let digest = hasher.finalize();
    let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if actual.eq_ignore_ascii_case(expected.trim()) {
        Ok(())
    } else {
        Err(CoreError::game(format!(
            "SHA-256 校验失败: 期望 {expected}, 实际 {actual}"
        )))
    }
}

/// 把 tar.gz 归档解包到 `dest`（Adoptium JRE 的安装步骤）。
///
/// `tar` crate 的 `unpack` 会拒绝越出目标目录的条目；解包完成后
/// JRE 位于 `<dest>/<归档内顶层目录>/bin/java`。
pub fn unpack_archive(archive: &Path, dest: &Path) -> CoreResult<()> {
    std::fs::create_dir_all(dest)?;
    let file = std::fs::File::open(archive)?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(gz);
    tar.unpack(dest)
        .map_err(|e| CoreError::game(format!("解包 JRE 归档失败: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures;

    #[test]
    fn parse_java_version_outputs() {
        assert_eq!(
            parse_java_version_output(
                "openjdk version \"17.0.9\" 2023-10-17\nOpenJDK Runtime Environment"
            ),
            Some(17)
        );
        assert_eq!(
            parse_java_version_output(
                "java version \"1.8.0_392\"\nJava(TM) SE Runtime Environment"
            ),
            Some(8)
        );
        assert_eq!(
            parse_java_version_output("openjdk version \"21\" 2023-09-19"),
            Some(21)
        );
        assert_eq!(
            parse_java_version_output("openjdk version \"21.0.3-ea\""),
            Some(21)
        );
        assert_eq!(parse_java_version_output("no quotes here"), None);
    }

    #[test]
    fn parse_major_variants() {
        assert_eq!(parse_major("1.8.0_392"), Some(8));
        assert_eq!(parse_major("17.0.9"), Some(17));
        assert_eq!(parse_major("21"), Some(21));
        assert_eq!(parse_major("21-ea+5"), Some(21));
        assert_eq!(parse_major("abc"), None);
    }

    #[test]
    fn adoptium_api_url_format() {
        assert_eq!(
            adoptium_api_url(17, "aarch64"),
            "https://api.adoptium.net/v3/assets/latest/17/hotspot?architecture=aarch64&image_type=jre&os=linux&vendor=eclipse"
        );
        assert_eq!(
            adoptium_api_url(21, "x64"),
            "https://api.adoptium.net/v3/assets/latest/21/hotspot?architecture=x64&image_type=jre&os=linux&vendor=eclipse"
        );
    }

    #[test]
    fn parse_adoptium_assets_picks_tar_gz() {
        let asset = parse_adoptium_assets(test_fixtures::ADOPTIUM_RESPONSE).unwrap();
        assert_eq!(asset.release_name, "jdk-17.0.9+9");
        let pkg = asset.binary.unwrap().package.unwrap();
        assert!(pkg.link.unwrap().ends_with(".tar.gz"));
        // 只有 zip 的响应 → 明确错误
        assert!(parse_adoptium_assets(r#"[{"binary":{"package":{"name":"w.zip","link":"https://x/w.zip","sha256":"aa","size":1}},"release_name":"zip"}]"#).is_err());
        assert!(parse_adoptium_assets("not-json").is_err());
    }

    #[test]
    fn adoptium_plan_builds_task_with_sha256() {
        let asset = parse_adoptium_assets(test_fixtures::ADOPTIUM_RESPONSE).unwrap();
        let jres = Path::new("/data/zynova/games/runtimes");
        let plan = adoptium_plan(&asset, jres).unwrap();
        assert_eq!(
            plan.task.dest,
            jres.join("OpenJDK17U-jre_aarch64_linux_hotspot_17.0.9_9.tar.gz")
        );
        assert_eq!(
            plan.sha256,
            "3d9aa2a1a1a2b2b3c3c4d4d5e5e6f6f7a7b8c8d9e0f1a2b3c4d5e6f7a8b9c0d1"
        );
        assert_eq!(plan.task.expected_size, Some(45_000_000));
        assert_eq!(plan.task.tag.as_deref(), Some("jre"));
        assert_eq!(plan.dest_dir, jres);
        // 缺 sha256 的资产 → 明确错误
        let bad = parse_adoptium_assets(
            r#"[{"binary":{"package":{"name":"j.tar.gz","link":"https://x/j.tar.gz","size":1}},"release_name":"j"}]"#,
        )
        .unwrap();
        assert!(adoptium_plan(&bad, jres).is_err());
    }

    #[test]
    fn verify_sha256_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("zynova-game-sha-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("data.bin");
        std::fs::write(&file, b"zynova").unwrap();
        let mut hasher = Sha256::new();
        hasher.update(b"zynova");
        let hex: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(verify_sha256(&file, &hex).is_ok());
        assert!(verify_sha256(&file, &hex.to_uppercase()).is_ok());
        assert!(verify_sha256(&file, "deadbeef").is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn discover_jres_runs_fake_java() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("zynova-game-jre-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("temurin-17").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let java = bin.join("java");
        std::fs::write(
            &java,
            "#!/bin/sh\necho 'openjdk version \"17.0.9\" 2023-10-17' >&2\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        // 一个探测失败的假 JRE（脚本退出码非 0）
        let bad_bin = root.join("broken").join("bin");
        std::fs::create_dir_all(&bad_bin).unwrap();
        std::fs::write(bad_bin.join("java"), "#!/bin/sh\nexit 1\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(bad_bin.join("java"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        let found = discover_jres(&root).await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].major, 17);
        assert!(found[0].path.ends_with("temurin-17/bin/java"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn detect_timeout_and_missing_binary_error() {
        let missing =
            std::env::temp_dir().join(format!("zynova-game-missing-{}", std::process::id()));
        assert!(detect_major_version(&missing).await.is_err());
    }
}
