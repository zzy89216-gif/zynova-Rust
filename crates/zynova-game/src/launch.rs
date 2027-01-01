// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 启动命令构建与真实进程启动。
//!
//! [`build_launch_command`] 是纯函数：版本 JSON + [`LaunchContext`] +
//! [`LaunchOptions`] → 完整命令向量，形如
//! `java <JVM 参数> <mainClass> <游戏参数>`：
//!
//! 1. 版本 JSON 的 JVM 参数（规则过滤 + `${…}` 变量替换）；
//! 2. `-Xms` / `-Xmx`（内存）、`-Djava.library.path=<natives>`、
//!    `-Dminecraft.launcher.brand/version`、`-cp <classpath>`；
//! 3. 用户附加 JVM 参数（追加在最后，便于覆盖默认值）；
//! 4. `mainClass`；
//! 5. 游戏参数：固定标准块（`--username --version --gameDir --assetsDir
//!    --assetIndex --uuid --accessToken --clientId --xuid --userType
//!    --versionType`）+ 版本 JSON 里的额外参数（标准键值对会被去重跳过）；
//!    老版本没有 `arguments` 时改用 `minecraftArguments` 替换占位符。
//!
//! [`spawn`] 用 `tokio::process` 真实启动进程（stdout / stderr 行级 pipe
//! 到 tracing 并返回退出状态），面向桌面平台；**Android 平台的游戏进程由
//! 原生桥接层负责启动**，桥接层可以直接复用本模块构建出的命令向量。

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, BufReader};
use zynova_core::{CoreError, CoreResult};

use crate::rules::{evaluate, Features, OsContext};
use crate::version_json::VersionJson;

/// 启动器品牌名（`-Dminecraft.launcher.brand` 与 `${launcher_name}`）。
pub const LAUNCHER_BRAND: &str = "ZyNova Rust";

/// 标准游戏参数的旗标列表：版本 JSON 里与这些旗标重复的键值对
/// 会被固定标准块取代。
const STANDARD_GAME_FLAGS: &[&str] = &[
    "--username",
    "--version",
    "--gameDir",
    "--assetsDir",
    "--assetIndex",
    "--uuid",
    "--accessToken",
    "--clientId",
    "--xuid",
    "--userType",
    "--versionType",
];

/// 启动所需的账号与环境上下文。
#[derive(Debug, Clone)]
pub struct LaunchContext {
    /// 玩家名。
    pub username: String,
    /// 玩家 UUID（离线 / 正版均由上层提供）。
    pub uuid: String,
    /// 访问令牌（离线模式可传占位值 `0`）。
    pub access_token: String,
    /// 资产目录（assets）。
    pub assets_dir: PathBuf,
    /// 游戏目录（实例的 `.minecraft`）。
    pub game_dir: PathBuf,
    /// 版本名（留空时用版本 JSON 的 `id`）。
    pub version: String,
    /// 用户类型（msa / legacy / mojang）。
    pub user_type: String,
    /// 客户端 ID（没有可传空串）。
    pub client_id: String,
    /// Xbox XUID（没有可传空串）。
    pub xuid: String,
}

/// 启动选项（JVM 内存、目录、classpath 等）。
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// java 可执行文件路径。
    pub java_bin: PathBuf,
    /// 最大堆内存（MB）；0 表示不设置 `-Xms` / `-Xmx`。
    pub memory_mb: u32,
    /// natives 解包目录（`-Djava.library.path`）。
    pub natives_dir: PathBuf,
    /// 库根目录（`${library_directory}`）。
    pub libraries_dir: PathBuf,
    /// 完整 classpath 条目（含客户端 jar；可用 [`crate::libraries::classpath_entries`] 组装）。
    pub classpath: Vec<PathBuf>,
    /// 用户附加 JVM 参数（追加在版本参数之后，便于覆盖）。
    pub extra_jvm_args: Vec<String>,
    /// 规则求值用的平台上下文。
    pub os: OsContext,
    /// 规则求值用的特性开关。
    pub features: Features,
    /// 自定义窗口分辨率（供 `${resolution_width}` / `${resolution_height}`）。
    pub resolution: Option<(u32, u32)>,
}

impl LaunchOptions {
    /// 以当前平台上下文构造默认选项（2048 MB 内存）。
    pub fn new(java_bin: PathBuf) -> Self {
        Self {
            java_bin,
            memory_mb: 2048,
            natives_dir: PathBuf::new(),
            libraries_dir: PathBuf::new(),
            classpath: Vec::new(),
            extra_jvm_args: Vec::new(),
            os: OsContext::current(),
            features: Features::new(),
            resolution: None,
        }
    }
}

/// classpath 分隔符（Unix `:`，Windows `;`）。
pub fn path_separator() -> &'static str {
    if cfg!(windows) {
        ";"
    } else {
        ":"
    }
}

/// 构建完整的启动命令向量（纯函数）。
pub fn build_launch_command(
    version: &VersionJson,
    ctx: &LaunchContext,
    opts: &LaunchOptions,
) -> CoreResult<Vec<String>> {
    if version.main_class.trim().is_empty() {
        return Err(CoreError::game(format!(
            "版本 {} 缺少 mainClass，无法构建启动命令",
            version.id
        )));
    }
    let classpath = opts
        .classpath
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(path_separator());
    let version_name = if ctx.version.trim().is_empty() {
        version.id.clone()
    } else {
        ctx.version.clone()
    };

    let mut cmd: Vec<String> = Vec::with_capacity(32);
    cmd.push(opts.java_bin.display().to_string());

    // 1) 版本 JSON 的 JVM 参数（规则过滤 + 变量替换）
    for arg in version.jvm_arguments() {
        if !evaluate(arg.rules(), &opts.os, &opts.features) {
            continue;
        }
        for raw in arg.values() {
            let resolved =
                |name: &str| jvm_var(name, version, ctx, opts, &classpath, &version_name);
            cmd.push(substitute_vars(raw, &resolved));
        }
    }
    // 2) 内存
    if opts.memory_mb > 0 {
        cmd.push(format!("-Xms{}M", opts.memory_mb));
        cmd.push(format!("-Xmx{}M", opts.memory_mb));
    }
    // 3) natives 与启动器标识
    cmd.push(format!(
        "-Djava.library.path={}",
        opts.natives_dir.display()
    ));
    cmd.push(format!("-Dminecraft.launcher.brand={LAUNCHER_BRAND}"));
    cmd.push(format!(
        "-Dminecraft.launcher.version={}",
        env!("CARGO_PKG_VERSION")
    ));
    // 4) classpath
    cmd.push("-cp".to_string());
    cmd.push(classpath);
    // 5) 用户附加 JVM 参数
    cmd.extend(opts.extra_jvm_args.iter().cloned());
    // 6) 主类
    cmd.push(version.main_class.trim().to_string());
    // 7) 游戏参数
    cmd.extend(game_args(version, ctx, opts, &version_name));
    Ok(cmd)
}

/// 固定标准游戏参数块（1.13+ 版本 JSON 之外兜底；老版本改用
/// `minecraftArguments`）。
pub fn canonical_game_args(
    version: &VersionJson,
    ctx: &LaunchContext,
    version_name: &str,
) -> Vec<String> {
    vec![
        "--username".to_string(),
        ctx.username.clone(),
        "--version".to_string(),
        version_name.to_string(),
        "--gameDir".to_string(),
        ctx.game_dir.display().to_string(),
        "--assetsDir".to_string(),
        ctx.assets_dir.display().to_string(),
        "--assetIndex".to_string(),
        version.asset_index_id().to_string(),
        "--uuid".to_string(),
        ctx.uuid.clone(),
        "--accessToken".to_string(),
        ctx.access_token.clone(),
        "--clientId".to_string(),
        ctx.client_id.clone(),
        "--xuid".to_string(),
        ctx.xuid.clone(),
        "--userType".to_string(),
        ctx.user_type.clone(),
        "--versionType".to_string(),
        version.kind.clone(),
    ]
}

/// 游戏参数段：标准块 + 版本 JSON 的额外参数（老版本用 minecraftArguments）。
fn game_args(
    version: &VersionJson,
    ctx: &LaunchContext,
    opts: &LaunchOptions,
    version_name: &str,
) -> Vec<String> {
    let resolve = |name: &str| game_var(name, version, ctx, opts, version_name);
    let json_args = version.game_arguments();
    if json_args.is_empty() {
        // 老版本：替换 minecraftArguments 里的占位符
        return match version.minecraft_arguments.as_deref() {
            Some(legacy) => legacy
                .split_whitespace()
                .map(|token| substitute_vars(token, &resolve))
                .collect(),
            None => canonical_game_args(version, ctx, version_name),
        };
    }
    let mut out = canonical_game_args(version, ctx, version_name);
    let mut skip_next = false;
    for arg in json_args {
        if !evaluate(arg.rules(), &opts.os, &opts.features) {
            continue;
        }
        for raw in arg.values() {
            let token = substitute_vars(raw, &resolve);
            if skip_next {
                // 上一轮丢弃了标准旗标，其值一并跳过（由标准块提供）
                skip_next = false;
                continue;
            }
            if STANDARD_GAME_FLAGS.contains(&token.as_str()) {
                skip_next = true;
                continue;
            }
            out.push(token);
        }
    }
    out
}

/// 游戏参数侧的变量表。
fn game_var(
    name: &str,
    version: &VersionJson,
    ctx: &LaunchContext,
    opts: &LaunchOptions,
    version_name: &str,
) -> Option<String> {
    match name {
        "auth_player_name" => Some(ctx.username.clone()),
        // ${auth_uuid} 按原版语义不带连字符
        "auth_uuid" => Some(ctx.uuid.replace('-', "")),
        "auth_access_token" | "auth_session" | "auth_token" => Some(ctx.access_token.clone()),
        "auth_xuid" => Some(ctx.xuid.clone()),
        "clientid" | "client_id" => Some(ctx.client_id.clone()),
        "user_type" => Some(ctx.user_type.clone()),
        "user_properties" => Some("{}".to_string()),
        "version_name" => Some(version_name.to_string()),
        "version_type" => Some(version.kind.clone()),
        "game_directory" => Some(ctx.game_dir.display().to_string()),
        "assets_root" | "game_assets" => Some(ctx.assets_dir.display().to_string()),
        "assets_index_name" => Some(version.asset_index_id().to_string()),
        "launcher_name" => Some(LAUNCHER_BRAND.to_string()),
        "launcher_version" => Some(env!("CARGO_PKG_VERSION").to_string()),
        "resolution_width" => opts.resolution.map(|(w, _)| w.to_string()),
        "resolution_height" => opts.resolution.map(|(_, h)| h.to_string()),
        _ => None,
    }
}

/// JVM 参数侧的变量表（在游戏变量表之上追加 JVM 专属条目）。
fn jvm_var(
    name: &str,
    version: &VersionJson,
    ctx: &LaunchContext,
    opts: &LaunchOptions,
    classpath: &str,
    version_name: &str,
) -> Option<String> {
    match name {
        "natives_directory" => Some(opts.natives_dir.display().to_string()),
        "classpath" | "cp" => Some(classpath.to_string()),
        "classpath_separator" => Some(path_separator().to_string()),
        "library_directory" => Some(opts.libraries_dir.display().to_string()),
        _ => game_var(name, version, ctx, opts, version_name),
    }
}

/// 把文本中的 `${…}` 占位符替换为 `resolve` 给出的值；
/// 未识别的占位符原样保留。
fn substitute_vars(text: &str, resolve: &dyn Fn(&str) -> Option<String>) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            if let Some(end_rel) = text[i + 2..].find('}') {
                let name = &text[i + 2..i + 2 + end_rel];
                if let Some(value) = resolve(name) {
                    out.push_str(&value);
                    i += 2 + end_rel + 1;
                    continue;
                }
            }
        }
        match text[i..].chars().next() {
            Some(ch) => {
                out.push(ch);
                i += ch.len_utf8();
            }
            None => break,
        }
    }
    out
}

/// 真实启动游戏进程（桌面平台）。
///
/// stdout / stderr 按行 pipe 到 tracing（`zynova_game::launch` target），
/// 返回进程退出状态。**Android 平台上游戏进程由原生桥接层负责启动**，
/// 不走本函数；桥接层可复用 [`build_launch_command`] 的输出。
pub async fn spawn(command: &[String], working_dir: &Path) -> CoreResult<std::process::ExitStatus> {
    let Some((program, args)) = command.split_first() else {
        return Err(CoreError::game("启动命令为空"));
    };
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(working_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tracing::info!(
        target: "zynova_game::launch",
        "启动游戏进程: {program} {}",
        args.join(" ")
    );
    let mut child = cmd
        .spawn()
        .map_err(|e| CoreError::game(format!("启动游戏进程失败: {e}")))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_task = tokio::spawn(pipe_to_tracing(stdout, "stdout"));
    let err_task = tokio::spawn(pipe_to_tracing(stderr, "stderr"));
    let status = child
        .wait()
        .await
        .map_err(|e| CoreError::game(format!("等待游戏进程退出失败: {e}")))?;
    let _ = tokio::join!(out_task, err_task);
    Ok(status)
}

/// 把子进程输出按行写入 tracing。
async fn pipe_to_tracing<S>(stream: Option<S>, label: &'static str)
where
    S: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let Some(stream) = stream else {
        return;
    };
    let mut lines = BufReader::new(stream).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::info!(target: "zynova_game::launch", "[MC-{label}] {line}");
    }
}

/// 从版本库坐标列表探测要求的 LWJGL 主版本（启动引擎接缝，Rust 自有实现）。
///
/// 解析 `org.lwjgl:lwjgl:X.Y.Z` / `org.lwjgl.lwjgl:lwjgl:X.Y.Z` 坐标，
/// 返回去掉句点后的整数（如 3.3.3→333、3.4.1→341、2.9.9→299）；
/// 无法确定时返回 0（调用方默认按 LWJGL3 处理）。语义与原 vendored
/// Kotlin `detectLwjglVersion` 保持一致：取第一个落在 200..=999 的结果，
/// 越界或无法解析的坐标跳过继续找。
pub fn detect_lwjgl_version<'a>(library_names: impl IntoIterator<Item = &'a str>) -> i32 {
    for name in library_names {
        let prefix = if name.starts_with("org.lwjgl.lwjgl:lwjgl:") {
            "org.lwjgl.lwjgl:lwjgl:"
        } else if name.starts_with("org.lwjgl:lwjgl:") {
            "org.lwjgl:lwjgl:"
        } else {
            continue;
        };
        let digits: String = name[prefix.len()..]
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .filter(|c| *c != '.')
            .collect();
        if let Ok(version) = digits.parse::<i32>() {
            if (200..=999).contains(&version) {
                return version;
            }
        }
    }
    0
}

/// LWJGL 版本整数 -> 组件目录名。
/// 版本 >= 3.4.1 -> 3.4.1 组件；否则（含 LWJGL2 桥接场景）-> 3.3.3 组件。
pub fn lwjgl_version_dir(lwjgl_version: i32) -> &'static str {
    if lwjgl_version >= 341 {
        "3.4.1"
    } else {
        "3.3.3"
    }
}

/// 库坐标 -> 本地相对路径（启动/下载接缝，Rust 自有实现）。
///
/// 语义与原 vendored Kotlin `getLibraryPath` 的标准路径一致：
/// `group:artifact:version[:classifier]` ->
/// `[base/libraries/]group/路径/artifact/version/artifact-version[-classifier].jar`
/// （分隔符用 `/`，Android/Linux 与 Kotlin `File.separator` 一致）。
/// 以下情形返回 `None` 让调用方回退 vendored 逻辑：
/// 坐标段数 < 3（原逻辑抛异常）、OptiFine 特殊库（原逻辑要查
/// installer jar 是否存在，属文件系统判断，不在纯计算里做）。
pub fn library_path(original: &str, base_folder: Option<&str>) -> Option<String> {
    let parts: Vec<&str> = original.split(':').collect();
    if parts.len() < 3 {
        return None;
    }
    let (group, artifact, version) = (parts[0], parts[1], parts[2]);
    if group == "optifine" && artifact == "OptiFine" && version.starts_with("1.") {
        return None;
    }
    let classifier = parts.get(3).copied().unwrap_or("");
    let suffix = if classifier.is_empty() {
        String::new()
    } else {
        format!("-{classifier}")
    };
    let jar = format!("{artifact}-{version}{suffix}.jar");
    let group_path = group.replace('.', "/");
    let mut segments: Vec<String> = Vec::new();
    if let Some(base) = base_folder {
        segments.push(format!("{base}/libraries"));
    }
    segments.push(group_path);
    segments.push(artifact.to_string());
    segments.push(version.to_string());
    segments.push(jar);
    Some(segments.join("/"))
}

/// LWJGL jar 在 classpath 中的排序权重（启动引擎接缝，Rust 自有实现）。
///
/// 语义与原 vendored Kotlin `lwjglJarOrder` 一致：核心 `lwjgl.jar` 最前，
/// 合并模块 jar 次之，其余 jar 居中，桥接层 `lwjgl-lwjglx.jar` 最后
/// （仅 LWJGL2 使用，调用方负责过滤）。
pub fn lwjgl_jar_order(name: &str, version_dir: &str) -> i32 {
    match name {
        "lwjgl.jar" => 0,
        n if n == format!("lwjgl-{version_dir}-merged-modules.jar") => 1,
        "lwjgl-lwjglx.jar" => 3,
        _ => 2,
    }
}

/// 语义版本比较（版本解析接缝，Rust 自有实现）。
///
/// 语义与原 vendored Kotlin `compareSemanticVersion` 一致：取 `-`/`+`
/// 之前的核心段，按 `.` 切分逐段比整数，无法解析的段按 0，缺段按 0 补齐。
/// 返回 -1/0/1。
pub fn compare_semantic_version(a: &str, b: &str) -> i32 {
    fn parse(version: &str) -> Vec<i64> {
        let core = version.split('-').next().unwrap_or("");
        let core = core.split('+').next().unwrap_or("");
        core.split('.')
            .map(|s| s.parse::<i64>().unwrap_or(0))
            .collect()
    }
    let (pa, pb) = (parse(a), parse(b));
    for i in 0..pa.len().max(pb.len()) {
        let ca = pa.get(i).copied().unwrap_or(0);
        let cb = pb.get(i).copied().unwrap_or(0);
        if ca != cb {
            return if ca < cb { -1 } else { 1 };
        }
    }
    0
}

/// JRE 主版本解析（启动引擎接缝，Rust 自有实现）。
///
/// 语义与原 vendored Kotlin `RuntimesManager.loadRuntime` 一致：
/// 旧式 `1.8.0_402` 取第二段（8），新式 `21.0.3` 取第一段（21），
/// 无法解析返回 0。
pub fn java_major_version(version: &str) -> i32 {
    let mut parts = version.split('.');
    let first = parts.next().unwrap_or("");
    if first == "1" {
        parts.next().and_then(|s| s.parse().ok()).unwrap_or(0)
    } else {
        first.parse().unwrap_or(0)
    }
}

/// 启动参数拆分（启动引擎接缝，Rust 自有实现）。
///
/// 语义与原 vendored Kotlin `LaunchArgs.splitAndFilterEmpty` 一致：
/// 按单个空格拆分，丢弃空段（连续空格/首尾空格不产生空参数）。
pub fn split_launch_args(arg: &str) -> Vec<String> {
    arg.split(' ')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// module path 条目解析（启动引擎接缝，Rust 自有实现）。
/// 语义与 vendored Kotlin `LaunchArgs.findModulePath` 一致：兼容
/// `-p <path>` / `--module-path <path>` / `--module-path=<path>`，
/// 条目按 `:` 拆分并丢弃空段。
pub fn module_path_entries(jvm_args: &[String]) -> Vec<String> {
    let mut values = Vec::new();
    let mut i = 0;
    while i < jvm_args.len() {
        let arg = &jvm_args[i];
        if arg == "-p" || arg == "--module-path" {
            if let Some(v) = jvm_args.get(i + 1) {
                values.push(v.clone());
            }
            i += 2;
            continue;
        }
        if let Some(v) = arg.strip_prefix("--module-path=") {
            values.push(v.to_string());
        }
        i += 1;
    }
    values
        .iter()
        .flat_map(|v| v.split(':'))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// 是否禁用 Base64 intrinsic（启动引擎接缝，Rust 自有实现）。
/// 语义与 vendored Kotlin `shouldDisableBase64Intrinsics` 一致。
pub fn should_disable_base64_intrinsics(
    arch: Option<&str>,
    java_version: i32,
    version_string: Option<&str>,
) -> bool {
    let arch = match arch {
        Some(a) => a,
        None => return false,
    };
    if arch != "x86_64" && arch != "amd64" {
        return false;
    }
    match java_version {
        18 | 19 | 20 | 22 | 23 | 24 | 26 => true,
        17 => version_string.is_some_and(|v| {
            compare_semantic_version(v, "17.0.6") >= 0
                && compare_semantic_version(v, "17.0.21.1") < 0
        }),
        21 => version_string.is_some_and(|v| compare_semantic_version(v, "21.0.13.1") < 0),
        25 => version_string.is_some_and(|v| compare_semantic_version(v, "25.0.5.1") < 0),
        27 => version_string.is_some_and(|v| compare_semantic_version(v, "27.0.1.1") < 0),
        _ => false,
    }
}

/// options.txt 解析（启动引擎接缝，Rust 自有实现）。
/// 语义与 vendored Kotlin `MCOptions.loadInternal` 一致：每行取第一个
/// `:` 分隔，冒号不在行首才算有效；重复键后者覆盖。
pub fn parse_mc_options(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if let Some(idx) = line.find(':').filter(|&i| i > 0) {
            let (k, v) = (line[..idx].to_string(), line[idx + 1..].to_string());
            if let Some(slot) = out.iter_mut().find(|(ek, _)| *ek == k) {
                slot.1 = v;
            } else {
                out.push((k, v));
            }
        }
    }
    out
}

/// 解析 module-info.class 的模块名（启动引擎接缝，Rust 自有实现）。
/// 语义与 vendored Kotlin `LaunchArgs.readModuleName(bytes)` 一致：
/// 校验魔数、逐项跳常量池、跳字段/方法表，在类级属性里找 Module
/// 属性；魔数不对、截断、未知常量池标签、无 Module 属性一律返回
/// `None`（调用方回退原 vendored 逻辑），畸形输入不 panic。
pub fn module_name_from_class(bytes: &[u8]) -> Option<String> {
    struct Cursor<'a> {
        bytes: &'a [u8],
        pos: usize,
    }
    impl Cursor<'_> {
        fn u8(&mut self) -> Option<u8> {
            let v = *self.bytes.get(self.pos)?;
            self.pos += 1;
            Some(v)
        }
        fn u16(&mut self) -> Option<u16> {
            let hi = self.u8()? as u16;
            let lo = self.u8()? as u16;
            Some((hi << 8) | lo)
        }
        fn u32(&mut self) -> Option<u32> {
            let hi = self.u16()? as u32;
            let lo = self.u16()? as u32;
            Some((hi << 16) | lo)
        }
        fn skip(&mut self, len: usize) -> Option<()> {
            self.pos = self.pos.checked_add(len)?;
            if self.pos > self.bytes.len() {
                return None;
            }
            Some(())
        }
        fn take(&mut self, len: usize) -> Option<&[u8]> {
            let end = self.pos.checked_add(len)?;
            let slice = self.bytes.get(self.pos..end)?;
            self.pos = end;
            Some(slice)
        }
        /// 跳过字段或方法结构（与 vendored `skipMember` 一致）。
        fn skip_member(&mut self) -> Option<()> {
            self.u16()?;
            self.u16()?;
            self.u16()?;
            for _ in 0..self.u16()? {
                self.u16()?;
                let len = self.u32()? as i32;
                if len < 0 {
                    return None;
                }
                self.skip(len as usize)?;
            }
            Some(())
        }
    }

    let mut cur = Cursor { bytes, pos: 0 };
    if cur.u32()? != 0xCAFE_BABE {
        return None;
    }
    cur.u16()?; // minor_version
    cur.u16()?; // major_version

    let constant_pool_count = cur.u16()? as usize;
    let mut utf8_pool: std::collections::HashMap<usize, String> = Default::default();
    let mut module_pool: std::collections::HashMap<usize, usize> = Default::default();
    let mut index = 1;
    while index < constant_pool_count {
        match cur.u8()? {
            1 => {
                // CONSTANT_Utf8（Kotlin 按标准 UTF-8 解码，非法序列替换）
                let len = cur.u16()? as usize;
                let data = cur.take(len)?;
                utf8_pool.insert(index, String::from_utf8_lossy(data).into_owned());
            }
            19 => {
                // CONSTANT_Module
                module_pool.insert(index, cur.u16()? as usize);
            }
            7 | 8 | 16 | 20 => {
                cur.u16()?;
            }
            15 => {
                // CONSTANT_MethodHandle
                cur.u8()?;
                cur.u16()?;
            }
            9 | 10 | 11 | 12 | 17 | 18 => {
                cur.u16()?;
                cur.u16()?;
            }
            3 | 4 => {
                cur.u32()?;
            }
            5 | 6 => {
                // Long / Double 各占两个常量池槽位
                cur.skip(8)?;
                index += 1;
            }
            _ => return None,
        }
        index += 1;
    }

    // 跳过 access_flags、this_class、super_class 与 interfaces 表
    cur.u16()?;
    cur.u16()?;
    cur.u16()?;
    for _ in 0..cur.u16()? {
        cur.u16()?;
    }
    // 跳过字段表与方法表
    for _ in 0..cur.u16()? {
        cur.skip_member()?;
    }
    for _ in 0..cur.u16()? {
        cur.skip_member()?;
    }

    // 在类级属性里找 Module 属性：module_name_index 紧跟 attribute_length
    for _ in 0..cur.u16()? {
        let name_index = cur.u16()? as usize;
        let length = cur.u32()? as i32;
        if utf8_pool.get(&name_index).map(String::as_str) == Some("Module") && length >= 6 {
            let module_name_index = cur.u16()? as usize;
            return module_pool
                .get(&module_name_index)
                .and_then(|name| utf8_pool.get(name).cloned());
        }
        if length < 0 {
            return None;
        }
        cur.skip(length as usize)?;
    }
    None
}

/// 启动参数 `${}` 占位符替换（启动引擎接缝，Rust 自有实现）。
/// 语义与 vendored Kotlin `insertJSONValueList` 一致：对每个参数按
/// 键值对的给定顺序逐对做字面替换（顺序会影响值里再含 `${}` 的
/// 结果，所以桥接传有序键值对列表而不是 Map）；未知占位符原样保留。
pub fn insert_json_values(args: &[String], pairs: &[(String, String)]) -> Vec<String> {
    args.iter()
        .map(|arg| {
            pairs.iter().fold(arg.clone(), |acc, (k, v)| {
                acc.replace(&format!("${{{k}}}"), v)
            })
        })
        .collect()
}

/// Kotlin `Char.isWhitespace` 的字符集（Java `isWhitespace` ∪
/// `isSpaceChar`）。与 Rust `char::is_whitespace`（Unicode
/// White_Space）有差异：如 U+001C–U+001F 在 Kotlin 里算空白、
/// U+0085 不算；这里按 Kotlin 语义钉住，避免拆分结果漂移。
fn is_kotlin_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{000B}'
            | '\u{000C}'
            | '\r'
            | '\u{001C}'..='\u{001F}'
            | ' '
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// 带引号参数拆分（启动引擎接缝，Rust 自有实现）。
/// 语义与 vendored Kotlin `splitPreservingQuotes` 一致：引号内分隔符
/// 不拆、引号本身不进结果、转义引号（前一字符为 `\`）不切换状态；
/// 分隔符为 `' '` 时按任意 Kotlin 空白拆分，否则只认该字符；
/// 连续分隔符与未闭合引号都不产生空段。
pub fn split_preserving_quotes(text: &str, delimiter: char) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if c == '"' && prev != Some('\\') {
            in_quotes = !in_quotes;
        } else if (if delimiter == ' ' {
            is_kotlin_whitespace(c)
        } else {
            c == delimiter
        }) && !in_quotes
        {
            if !current.is_empty() {
                result.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
        prev = Some(c);
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

/// HMCL 式参数 tokenize（接缝，Rust 自有实现）。语义同 vendored
/// Kotlin `tokenize`：单引号原样、双引号内反引号转义与 $变量、
/// 裸 $变量，未知变量保留 $名，无效变量保留 $。
pub fn tokenize(text: &str, vars: &[(String, String)]) -> Vec<String> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    let lookup = |name: &str| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let var_end = |start: usize| -> Option<usize> {
        if start >= chars.len()
            || !(chars[start].is_alphabetic() || chars[start] == '_' || chars[start] == '$')
        {
            return None;
        }
        let mut p = start + 1;
        while p < chars.len() && (chars[p].is_alphanumeric() || chars[p] == '_' || chars[p] == '$')
        {
            p += 1;
        }
        Some(p)
    };
    while i < chars.len() {
        match chars[i] {
            '\'' => {
                let end = (i + 1..chars.len())
                    .find(|&j| chars[j] == '\'')
                    .unwrap_or(chars.len());
                cur.extend(&chars[i + 1..end]);
                i = end + 1;
            }
            '"' => {
                i += 1;
                while i < chars.len() {
                    let ch = chars[i];
                    i += 1;
                    match ch {
                        '"' => break,
                        '`' => {
                            if i < chars.len() {
                                let esc = chars[i];
                                i += 1;
                                cur.push(match esc {
                                    'a' => '\u{7}',
                                    'b' => '\u{8}',
                                    'f' => '\u{c}',
                                    'n' => '\n',
                                    'r' => '\r',
                                    't' => '\t',
                                    'v' => '\u{b}',
                                    o => o,
                                });
                            }
                        }
                        '$' => match var_end(i) {
                            Some(e) => {
                                let name: String = chars[i..e].iter().collect();
                                cur.push_str(&lookup(&name).unwrap_or_else(|| format!("${name}")));
                                i = e;
                            }
                            None => {
                                cur.push('$');
                            }
                        },
                        o => cur.push(o),
                    }
                }
            }
            '$' => match var_end(i + 1) {
                Some(e) => {
                    let name: String = chars[i + 1..e].iter().collect();
                    cur.push_str(&lookup(&name).unwrap_or_else(|| format!("${name}")));
                    i = e;
                }
                None => {
                    cur.push('$');
                    i += 1;
                }
            },
            ' ' => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                i += 1;
            }
            o => {
                cur.push(o);
                i += 1;
            }
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// `\uXXXX` 解码（接缝）。同 vendored `decodeUnicode`：
/// 逐个替换，代理对按 Java char 语义拼回。
pub fn decode_unicode(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut pending_high: Option<u32> = None;
    while i < chars.len() {
        if chars[i] == '\\'
            && i + 5 < chars.len() + 1
            && i + 6 <= chars.len()
            && chars[i + 1] == 'u'
            && chars[i + 2..i + 6].iter().all(|c| c.is_ascii_hexdigit())
        {
            let code =
                u32::from_str_radix(&chars[i + 2..i + 6].iter().collect::<String>(), 16).unwrap();
            if let Some(high) = pending_high.take() {
                if (0xDC00..0xE000).contains(&code) {
                    let cp = 0x10000 + ((high - 0xD800) << 10) + (code - 0xDC00);
                    out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                    i += 6;
                    continue;
                } else {
                    out.push('\u{fffd}');
                }
            }
            if (0xD800..0xDC00).contains(&code) {
                pending_high = Some(code);
            } else {
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
            }
            i += 6;
        } else {
            if pending_high.take().is_some() {
                out.push('\u{fffd}');
            }
            out.push(chars[i]);
            i += 1;
        }
    }
    if pending_high.is_some() {
        out.push('\u{fffd}');
    }
    out
}

/// 去 Minecraft 颜色码（接缝）。同 vendored `stripColorCodes`。
pub fn strip_color_codes(input: &str) -> String {
    let mut out = String::new();
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '§' {
            match chars.peek() {
                Some('0'..='9' | 'a'..='f' | 'k'..='o' | 'r' | 'A'..='F' | 'K'..='O' | 'R') => {
                    chars.next();
                }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 取标记与终止字符之间的子串（接缝，Rust 自有实现）。语义同 vendored
/// Kotlin `extractUntilCharacter`：找标记首次出现，取其后到终止字符
/// 首次出现之间的内容；标记或终止字符找不到返回 None。供
/// RuntimesManager 解析 JRE release 文件的 JAVA_VERSION / OS_ARCH。
pub fn extract_until_character(text: &str, what_for: &str, terminator: char) -> Option<String> {
    let start = text.find(what_for)? + what_for.len();
    let end = text[start..].find(terminator)? + start;
    Some(text[start..end].to_string())
}

/// 是否含中文字符/中文标点（接缝）。语义同 vendored Kotlin
/// `containsChinese` 的字符类 `[一-龥|！，。（）《》“”？：；【】]`
/// （原文字符类里含字面 `|`，照原样保留该行为）；空串返回 false。
pub fn contains_chinese(text: &str) -> bool {
    text.chars().any(|c| {
        ('\u{4e00}'..='\u{9fa5}').contains(&c)
            || matches!(
                c,
                '|' | '！'
                    | '，'
                    | '。'
                    | '（'
                    | '）'
                    | '《'
                    | '》'
                    | '“'
                    | '”'
                    | '？'
                    | '：'
                    | '；'
                    | '【'
                    | '】'
            )
    })
}

/// Levenshtein 编辑距离（接缝）。语义同 vendored Kotlin
/// `LevCalculator.calc`：按 Java CharSequence 的 UTF-16 代码单元
/// 计算（星平面字符占两个单元），供平台搜索结果排序。
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<u16> = a.encode_utf16().collect();
    let b: Vec<u16> = b.encode_utf16().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (cur[j] + 1)
                .min(prev[j + 1] + 1)
                .min(prev[j] + usize::from(ca != cb));
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Forge/NeoForge 构建版本四段解析（加载器安装接缝，Rust 自有实现）。
/// 语义同 vendored Kotlin `ForgeBuildVersion.parse`：按 `.`/`-` 拆分，
/// 非整数段丢弃，不足四段补 0，返回标准化 `major.minor.build.revision`。
fn forge_build_parts(version: &str) -> [i32; 4] {
    let parts: Vec<i32> = version
        .split(['.', '-'])
        .filter_map(|part| part.parse::<i32>().ok())
        .collect();
    [
        parts.first().copied().unwrap_or(0),
        parts.get(1).copied().unwrap_or(0),
        parts.get(2).copied().unwrap_or(0),
        parts.get(3).copied().unwrap_or(0),
    ]
}

pub fn forge_build_version(version: &str) -> String {
    let [major, minor, build, revision] = forge_build_parts(version);
    format!("{major}.{minor}.{build}.{revision}")
}

/// NeoForge 原始版本解析（加载器安装接缝）。语义同 vendored Kotlin
/// `NeoForgeVersion` 的 parseVersion/parseVersionName/parseInherit/baseUrl：
/// 返回 [标准化构建版本, 展示版本名, 对应 MC 版本, Maven baseUrl]。
/// 1.20.1 旧版人为映射到 19 开头；0 开头为特殊版本；26.1+ 新格式
/// 直接拼 MC 版本，其余按 1.<major>[.<minor>] 推导。
pub fn neoforge_version_info(raw_version: &str, is_legacy_forge: bool) -> [String; 4] {
    let build = if raw_version.contains("1.20.1") {
        forge_build_version(&format!("19.{}", raw_version.replace("1.20.1-", "")))
    } else {
        forge_build_version(raw_version.split('-').next().unwrap_or(""))
    };
    let version_name = if raw_version.contains("1.20.1") {
        raw_version.replace("1.20.1-", "")
    } else {
        raw_version.to_string()
    };
    let inherit = if raw_version.contains("1.20.1") {
        "1.20.1".to_string()
    } else if raw_version.starts_with("0.") {
        // vendored 用 replace("0.", "") 去掉全部出现，再取 '-' 前、最后 '.' 前
        let version_part = raw_version.replace("0.", "");
        let version_part = version_part.split('-').next().unwrap_or("");
        match version_part.rsplit_once('.') {
            Some((head, _)) => head.to_string(),
            None => version_part.to_string(),
        }
    } else {
        let [major, minor, build_part, _] = forge_build_parts(&build);
        if major >= 26 {
            if build_part > 0 {
                format!("{major}.{minor}.{build_part}")
            } else {
                format!("{major}.{minor}")
            }
        } else if minor != 0 {
            format!("1.{major}.{minor}")
        } else {
            format!("1.{major}")
        }
    };
    let package_name = if is_legacy_forge { "forge" } else { "neoforge" };
    let base_url = format!(
        "https://maven.neoforged.net/releases/net/neoforged/{package_name}/{raw_version}/{package_name}-{raw_version}"
    );
    [build, version_name, inherit, base_url]
}

/// Fabric/Quilt/LegacyFabric profile JSON 下载地址拼装（加载器安装接缝）。
/// 语义同 vendored Kotlin `FabricLikeVersion.loaderJsonUrl`：
/// MC 版本里的 `∞` 替换为 `infinite`。
pub fn fabric_like_profile_url(loader_url: &str, inherit: &str, version: &str) -> String {
    format!(
        "{loader_url}/{}/{version}/profile/json",
        inherit.replace('∞', "infinite")
    )
}

/// Forge 安装器下载地址拼装（加载器安装接缝）。语义同 vendored Kotlin
/// `ForgeVersions.getDownloadUrl`，base 由调用方传入（vendored 常量）。
pub fn forge_installer_url(
    base_url: &str,
    inherit: &str,
    file_version: &str,
    category: &str,
    file_extension: &str,
) -> String {
    format!(
        "{base_url}/{inherit}-{file_version}/forge-{inherit}-{file_version}-{category}.{file_extension}"
    )
}

/// Forge 安装处理器参数 token 替换（加载器安装接缝）。语义同 vendored
/// Kotlin `_ForgeLikeUtils.replaceTokens`：`{key}` 查表替换、`'...'` 原样
/// 输出、`\` 转义下一字符；未闭合/坏转义/缺 key 时返回 None，
/// 调用方回退 vendored 逻辑抛同样的 IllegalArgumentException。
pub fn forge_replace_tokens(tokens: &[(String, String)], value: &str) -> Option<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut buf = String::new();
    let mut x = 0;
    while x < chars.len() {
        let c = chars[x];
        if c == '\\' {
            if x == chars.len() - 1 {
                return None;
            }
            x += 1;
            buf.push(chars[x]);
        } else if c == '{' || c == '\'' {
            let mut key = String::new();
            let mut y = x + 1;
            loop {
                if y == chars.len() {
                    return None;
                }
                let d = chars[y];
                if d == '\\' {
                    if y == chars.len() - 1 {
                        return None;
                    }
                    y += 1;
                    key.push(chars[y]);
                } else if (c == '{' && d == '}') || (c == '\'' && d == '\'') {
                    x = y;
                    break;
                } else {
                    key.push(d);
                }
                y += 1;
            }
            if c == '\'' {
                buf.push_str(&key);
            } else {
                buf.push_str(&tokens.iter().find(|(k, _)| k == &key)?.1);
            }
        } else {
            buf.push(c);
        }
        x += 1;
    }
    Some(buf)
}

/// Forge 版本分支解析（加载器安装接缝）。语义同 vendored Kotlin
/// `ForgeVersion.parseVersion`：三个 1.8.9 特殊版本强制分支、1.7.10
/// 且 revision>=1300 时补分支，其余用传入分支；结果为标准化四段
/// 构建版本。vendored 会抛错的输入（1.7.10 无分支时第四段缺失/
/// 非整数）返回 None，调用方回退 vendored 抛同样的错。
pub fn forge_version_build(version: &str, branch: Option<&str>, inherit: &str) -> Option<String> {
    let modified_branch = if ["11.15.1.2318", "11.15.1.1902", "11.15.1.1890"].contains(&version) {
        Some("1.8.9")
    } else if branch.is_none() && inherit == "1.7.10" {
        let revision: i32 = version.split('.').nth(3)?.parse().ok()?;
        if revision >= 1300 {
            Some("1.7.10")
        } else {
            None
        }
    } else {
        branch
    };
    Some(forge_build_version(&match modified_branch {
        Some(b) => format!("{version}-{b}"),
        None => version.to_string(),
    }))
}

/// Forge 首选文件选择（加载器安装接缝）。语义同 vendored Kotlin
/// `ForgeVersions.determinePreferredFile`：installer.jar 优先于
/// universal.zip 优先于 client.zip，同优先级后出现者覆盖
/// （vendored 用 `<=` 比较）；无命中返回 (None, "unknown")。
/// 入参每项为 (category, format, hash)。
pub fn forge_preferred_file(
    files: &[(String, String, Option<String>)],
) -> (Option<String>, String) {
    let mut hash: Option<String> = None;
    let mut category = "unknown";
    let mut priority = -1;
    for (file_category, format, file_hash) in files {
        let (new_category, new_priority) = match (file_category.as_str(), format.as_str()) {
            ("installer", "jar") if priority <= 2 => ("installer", 2),
            ("universal", "zip") if priority <= 1 => ("universal", 1),
            ("client", "zip") if priority <= 0 => ("client", 0),
            _ => continue,
        };
        hash = file_hash.clone();
        category = new_category;
        priority = new_priority;
    }
    (hash, category.to_string())
}

/// NeoForge 无效版本判定（加载器安装接缝）。语义同 vendored Kotlin
/// `NeoForgeMergeableMaven.isVersionInvalid`：47.1.82 不可下载、
/// 含 -alpha 的版本跳过。
pub fn neoforge_version_invalid(version_id: &str) -> bool {
    version_id == "47.1.82" || version_id.contains("-alpha")
}

/// OptiFine 真实版本名（加载器安装接缝）。语义同 vendored Kotlin
/// `OptiFineVersion.realVersion`：去掉 inherit 前缀后按 Kotlin
/// 空白定义 trim。
pub fn optifine_real_version(display_name: &str, inherit: &str) -> String {
    display_name
        .strip_prefix(inherit)
        .unwrap_or(display_name)
        .trim_matches(is_kotlin_whitespace)
        .to_string()
}

/// Forge 官网 HTML 里 MD5 提取（加载器安装接缝）。语义同 vendored
/// Kotlin `parseInstaller`/`parseUniversal`/`parseClient`：取标记
/// 之后（标记缺失时 Kotlin substringAfter 返回整串）的第一处
/// `MD5:</strong> ` 后到 `<` 前的内容并 trim；无命中返回 None。
pub fn forge_html_md5(html: &str, marker: &str) -> Option<String> {
    let section = match html.find(marker) {
        Some(index) => &html[index + marker.len()..],
        None => html,
    };
    let mut rest = section;
    while let Some(index) = rest.find("MD5:</strong> ") {
        let after = &rest[index + "MD5:</strong> ".len()..];
        let value = after.split('<').next().unwrap_or("");
        if !value.is_empty() {
            return Some(value.trim_matches(is_kotlin_whitespace).to_string());
        }
        rest = after;
    }
    None
}

/// Cleanroom 安装器下载链接（加载器安装接缝）。语义同 vendored Kotlin
/// `CleanroomVersion.installerUrl`。
pub fn cleanroom_installer_url(version: &str) -> String {
    format!("https://hmcl-dev.github.io/metadata/cleanroom/files/cleanroom-{version}-installer.jar")
}

/// OptiFine 官网列表单条名称解析（加载器安装接缝）。语义同 vendored
/// Kotlin `OptiFineVersions.fetchOfficialVersions` 循环体：由 jar 名、
/// 日期、Forge 列推导 (displayName, fileName, version, inherit,
/// releaseDate, forgeVersion, isPreview)。Kotlin `replace` 为全量替换。
pub fn optifine_official_names(
    jar: &str,
    date: &str,
    forge: &str,
) -> (String, String, String, String, String, Option<String>, bool) {
    let raw_name = jar
        .strip_suffix(".jar")
        .unwrap_or(jar)
        .strip_prefix("preview_")
        .unwrap_or_else(|| jar.strip_suffix(".jar").unwrap_or(jar));
    let is_preview = jar.starts_with("preview_");
    let display_name = raw_name
        .replace('_', " ")
        .replace("OptiFine ", "")
        .replace("HD U ", "")
        .replace(".0 ", " ");
    let inherit = display_name.split(' ').next().unwrap_or("").to_string();
    let file_name = format!("{}{raw_name}.jar", if is_preview { "preview_" } else { "" });
    let version_name = if raw_name.contains(&format!("{inherit}.0_")) {
        format!(
            "{inherit}-{}",
            raw_name.replace(&format!("{inherit}.0_"), "")
        )
    } else {
        format!("{inherit}-{}", raw_name.replace(&format!("{inherit}_"), ""))
    };
    let parts: Vec<&str> = date.split('.').collect();
    let formatted_date = if parts.len() == 3 {
        format!("{}/{}/{}", parts[2], parts[1], parts[0])
    } else {
        date.to_string()
    };
    let forge_version = if forge.contains("N/A") {
        None
    } else {
        Some(
            forge
                .strip_prefix("Forge ")
                .unwrap_or(forge)
                .replace('#', "")
                .trim_matches(is_kotlin_whitespace)
                .to_string(),
        )
    };
    (
        display_name,
        file_name,
        version_name,
        inherit,
        formatted_date,
        forge_version,
        is_preview,
    )
}

/// OptiFine BMCLAPI 列表单条名称解析（加载器安装接缝）。语义同
/// vendored Kotlin `OptiFineVersions.fetchListWithBMCLAPI` 的 map 体：
/// 返回 (displayName, version, requiredForgeVersion, isPreview)，
/// 其中 N/A 判定不分大小写（同 vendored）。
pub fn optifine_bmcl_names(
    mc_version: &str,
    token_type: &str,
    patch: &str,
    forge: Option<&str>,
) -> (String, String, Option<String>, bool) {
    let display_name = format!(
        "{mc_version}{} {patch}",
        token_type.replace("HD_U", "").replace('_', " ")
    )
    .replace(".0 ", " ");
    let required_forge = forge
        .map(|f| f.replace("Forge ", "").replace('#', ""))
        .filter(|f| !f.to_lowercase().contains("n/a"));
    let version_name = format!(
        "{mc_version}-OptiFine_{}",
        format!("{token_type} {patch}")
            .replace(".0 ", " ")
            .replace(' ', "_")
            .replace(&format!("{mc_version}_"), "")
    );
    let is_preview = patch.to_lowercase().contains("pre");
    (display_name, version_name, required_forge, is_preview)
}

/// OptiFine adloadx 页面下载链接提取（加载器安装接缝）。语义同
/// vendored Kotlin 正则 `downloadx\?f=[^"'<>]+` 取第一处命中并拼
/// 官网前缀；无命中返回 None，调用方回退 vendored 得到同样的 null。
pub fn optifine_download_url(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(index) = rest.find("downloadx?f=") {
        let after = &rest[index..];
        let value_len = after
            .char_indices()
            .find(|(_, c)| matches!(c, '"' | '\'' | '<' | '>'))
            .map(|(i, _)| i)
            .unwrap_or(after.len());
        let value = &after[..value_len];
        if value.len() > "downloadx?f=".len() {
            return Some(format!("https://optifine.net/{value}"));
        }
        rest = &after["downloadx?f=".len()..];
    }
    None
}

/// Forge 官网 HTML 版本元信息提取（加载器安装接缝）。语义同 vendored
/// Kotlin `parseVersionFromHtml` 头部三条正则与推荐标签判定：返回
/// (name, branch, timeStr, isRecommended)；name 或 timeStr 无命中
/// 返回 None，调用方回退 vendored 得到同样的 null。日期解析与
/// 分类/MD5 仍 vendored。
pub fn forge_html_version_meta(html: &str) -> Option<(String, Option<String>, String, bool)> {
    // (?<=\D)\d+(\.\d+)+ ：前一字符存在且非 ASCII 数字处起的点分数字
    let bytes = html.as_bytes();
    let mut name: Option<(usize, usize)> = None;
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && !bytes[i - 1].is_ascii_digit() {
            let mut end = i;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let mut groups = 0;
            while end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
                end += 1;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                groups += 1;
            }
            if groups > 0 {
                name = Some((i, end));
                break;
            }
            i = end;
        } else {
            i += 1;
        }
    }
    let (start, end) = name?;
    let name = &html[start..end];
    let is_recommended =
        html.contains("promo-latest  fa") || html.contains("promo-recommended  fa");
    // (?<=-name-)[^-"]+(?=-[a-z]+\.[a-z]{3})
    let marker = format!("-{name}-");
    let mut branch = None;
    let mut rest = html;
    while let Some(index) = rest.find(&marker) {
        let after = &rest[index + marker.len()..];
        let capture_len = after
            .char_indices()
            .find(|(_, c)| matches!(c, '-' | '"'))
            .map(|(j, _)| j)
            .unwrap_or(after.len());
        let suffix = &after[capture_len..];
        let suffix_ok = suffix.strip_prefix('-').is_some_and(|s| {
            let lower = s.bytes().take_while(u8::is_ascii_lowercase).count();
            lower > 0
                && s.as_bytes().get(lower) == Some(&b'.')
                && s.bytes()
                    .skip(lower + 1)
                    .take(3)
                    .filter(u8::is_ascii_lowercase)
                    .count()
                    == 3
        });
        if capture_len > 0 && suffix_ok {
            branch = Some(after[..capture_len].to_string());
            break;
        }
        rest = after;
    }
    // (?<="download-time" title=")[^"]+
    let time_marker = "\"download-time\" title=\"";
    let time_start = html.find(time_marker)? + time_marker.len();
    let time_str = html[time_start..].split('"').next().unwrap_or("");
    if time_str.is_empty() {
        return None;
    }
    Some((
        name.to_string(),
        branch,
        time_str.to_string(),
        is_recommended,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures;
    use crate::version_json::parse_version_json;

    fn ctx() -> LaunchContext {
        LaunchContext {
            username: "Steve".to_string(),
            uuid: "b0be9f0a-3a1e-4b7e-9c8d-1234567890ab".to_string(),
            access_token: "token123".to_string(),
            assets_dir: PathBuf::from("/data/zynova/games/assets"),
            game_dir: PathBuf::from("/data/zynova/games/instances/test/.minecraft"),
            version: "1.20.1".to_string(),
            user_type: "msa".to_string(),
            client_id: "client-id-1".to_string(),
            xuid: "xuid258".to_string(),
        }
    }

    fn opts() -> LaunchOptions {
        LaunchOptions {
            java_bin: PathBuf::from("/usr/bin/java"),
            memory_mb: 4096,
            natives_dir: PathBuf::from("/data/zynova/games/instances/test/natives"),
            libraries_dir: PathBuf::from("/data/zynova/games/libraries"),
            classpath: vec![
                PathBuf::from(
                    "/data/zynova/games/libraries/com/mojang/logging/1.1.1/logging-1.1.1.jar",
                ),
                PathBuf::from("/data/zynova/games/versions/1.20.1/1.20.1.jar"),
            ],
            extra_jvm_args: vec!["-Dtest.flag=1".to_string()],
            os: OsContext::new("linux", "x86_64"),
            features: Features::new(),
            resolution: None,
        }
    }

    #[test]
    fn tokenize_seam() {
        let vars = vec![("name".into(), "Steve".into())];
        assert_eq!(
            tokenize("a 'b c' \"d $name\" $name $unknown $", &vars),
            vec!["a", "b c", "d Steve", "Steve", "$unknown", "$"]
        );
        assert_eq!(tokenize("\"a`nb\"", &[]), vec!["a\nb"]);
        assert!(tokenize("  ", &[]).is_empty());
    }
    #[test]
    fn decode_unicode_seam() {
        assert_eq!(decode_unicode(r"\u4e2d\u6587"), "中文");
        assert_eq!(decode_unicode(r"\ud83d\ude00"), "😀");
        assert_eq!(decode_unicode(r"a\u12"), r"a\u12");
    }
    #[test]
    fn strip_color_seam() {
        assert_eq!(strip_color_codes("§a绿§r白§x§"), "绿白§x§");
    }

    #[test]
    fn extract_until_character_seam() {
        let release = "JAVA_VERSION=\"21.0.3\"\nOS_ARCH=\"aarch64\"\n";
        assert_eq!(
            extract_until_character(release, "JAVA_VERSION=\"", '"'),
            Some("21.0.3".to_string())
        );
        assert_eq!(
            extract_until_character(release, "OS_ARCH=\"", '"'),
            Some("aarch64".to_string())
        );
        // 标记找不到 / 终止字符找不到 -> None（同 vendored）
        assert_eq!(extract_until_character(release, "NOPE=\"", '"'), None);
        assert_eq!(
            extract_until_character("JAVA_VERSION=\"21", "JAVA_VERSION=\"", '"'),
            None
        );
        // 标记与终止字符相邻 -> 空串；只取首次出现
        assert_eq!(
            extract_until_character("a=\"\" b=\"x\"", "a=\"", '"'),
            Some(String::new())
        );
    }
    #[test]
    fn contains_chinese_seam() {
        assert!(contains_chinese("机械动力 Create"));
        assert!(contains_chinese("hello。"));
        assert!(contains_chinese("【模组】"));
        // vendored 正则字符类含字面 '|'，照原样保留
        assert!(contains_chinese("a|b"));
        assert!(!contains_chinese("Create 6.0"));
        assert!(!contains_chinese(""));
    }
    #[test]
    fn levenshtein_seam() {
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert_eq!(levenshtein("create", "create"), 0);
        assert_eq!(levenshtein("", "abc"), 3);
        assert_eq!(levenshtein("abc", ""), 3);
        assert_eq!(levenshtein("", ""), 0);
        // UTF-16 代码单元语义：星平面字符占两个单元（同 Java CharSequence）
        assert_eq!(levenshtein("\u{1f600}", "a"), 2);
    }

    #[test]
    fn forge_build_version_seam() {
        assert_eq!(forge_build_version("47.2.0"), "47.2.0.0");
        assert_eq!(forge_build_version("14.23.5.2860"), "14.23.5.2860");
        // 非整数段丢弃（同 vendored mapNotNull toIntOrNull）
        assert_eq!(forge_build_version("1.20.1-47.2.0"), "1.20.1.47");
        assert_eq!(forge_build_version("beta"), "0.0.0.0");
        assert_eq!(forge_build_version(""), "0.0.0.0");
    }
    #[test]
    fn neoforge_version_info_seam() {
        // 1.20.1 旧版：构建版本人为 19 开头，展示名去掉前缀
        assert_eq!(
            neoforge_version_info("1.20.1-47.1.106", true),
            [
                "19.47.1.106",
                "47.1.106",
                "1.20.1",
                "https://maven.neoforged.net/releases/net/neoforged/forge/1.20.1-47.1.106/forge-1.20.1-47.1.106"
            ]
        );
        // 常规版：21.1.65 -> MC 1.21.1
        let info = neoforge_version_info("21.1.65", false);
        assert_eq!(info[0], "21.1.65.0");
        assert_eq!(info[1], "21.1.65");
        assert_eq!(info[2], "1.21.1");
        assert!(info[3].ends_with("/neoforge/21.1.65/neoforge-21.1.65"));
        // minor 为 0 时 MC 版本不带第三段；beta 后缀在构建版本里截断
        assert_eq!(neoforge_version_info("21.0.167-beta", false)[2], "1.21");
        // 26.1+ 新格式直接拼 MC 版本
        assert_eq!(neoforge_version_info("26.1.2.3", false)[2], "26.1.2");
        assert_eq!(neoforge_version_info("26.1.0.5", false)[2], "26.1");
        // 0 开头特殊版本
        assert_eq!(
            neoforge_version_info("0.25w14craftmine.3-beta", false)[2],
            "25w14craftmine"
        );
    }
    #[test]
    fn loader_download_url_seam() {
        assert_eq!(
            fabric_like_profile_url(
                "https://meta.fabricmc.net/v2/versions/loader",
                "1.21.1",
                "0.16.9"
            ),
            "https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.16.9/profile/json"
        );
        // ∞ 替换为 infinite（同 vendored）
        assert!(fabric_like_profile_url(
            "https://meta.fabricmc.net/v2/versions/loader",
            "∞",
            "0.16.9"
        )
        .contains("/infinite/"));
        assert_eq!(
            forge_installer_url(
                "https://files.minecraftforge.net/maven/net/minecraftforge/forge",
                "1.20.1",
                "47.2.0",
                "installer",
                "jar"
            ),
            "https://files.minecraftforge.net/maven/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar"
        );
    }
    #[test]
    fn forge_replace_tokens_seam() {
        let tokens = vec![
            ("MINECRAFT_JAR".into(), "/game/1.20.1.jar".into()),
            ("SIDE".into(), "client".into()),
        ];
        assert_eq!(
            forge_replace_tokens(&tokens, "--input {MINECRAFT_JAR} --side {SIDE}"),
            Some("--input /game/1.20.1.jar --side client".to_string())
        );
        // 单引号原样、反斜杠转义
        assert_eq!(
            forge_replace_tokens(&tokens, "'{SIDE}' \\{SIDE}"),
            Some("{SIDE} {SIDE}".to_string())
        );
        // 缺 key / 未闭合 / 坏转义 -> None（回退 vendored 抛错）
        assert_eq!(forge_replace_tokens(&tokens, "{NOPE}"), None);
        assert_eq!(forge_replace_tokens(&tokens, "{SIDE"), None);
        assert_eq!(forge_replace_tokens(&tokens, "abc\\"), None);
    }

    #[test]
    fn loader_install_seams_23_27() {
        // Forge 分支：特殊版本强制 1.8.9、1.7.10 高 revision 补分支
        assert_eq!(
            forge_version_build("11.15.1.2318", None, "1.8.9").as_deref(),
            Some("11.15.1.2318")
        );
        assert_eq!(
            forge_version_build("10.13.4.1614", None, "1.7.10").as_deref(),
            Some("10.13.4.1614")
        );
        assert_eq!(
            forge_version_build("10.13.2.1291", None, "1.7.10").as_deref(),
            Some("10.13.2.1291")
        );
        // 传入分支拼进版本后四段解析（分支非整数段被丢弃，同 vendored）
        assert_eq!(
            forge_version_build("47.2.0", Some("1.20.1"), "1.20.1").as_deref(),
            Some("47.2.0.1")
        );
        // 1.7.10 无分支且第四段缺失/非整数 -> None 回退 vendored 抛错
        assert_eq!(forge_version_build("10.13.4", None, "1.7.10"), None);
        assert_eq!(forge_version_build("10.13.4.x", None, "1.7.10"), None);

        // 首选文件：installer > universal > client，同级后者覆盖
        let files = vec![
            ("client".into(), "zip".into(), Some("c1".into())),
            ("universal".into(), "zip".into(), Some("u1".into())),
            ("installer".into(), "jar".into(), Some("i1".into())),
            ("universal".into(), "zip".into(), Some("u2".into())),
        ];
        assert_eq!(
            forge_preferred_file(&files),
            (Some("i1".into()), "installer".into())
        );
        let files = vec![
            ("universal".into(), "zip".into(), Some("u1".into())),
            ("universal".into(), "zip".into(), None),
        ];
        assert_eq!(forge_preferred_file(&files), (None, "universal".into()));
        assert_eq!(
            forge_preferred_file(&[("src".into(), "zip".into(), Some("s".into()))]),
            (None, "unknown".into())
        );

        // NeoForge 无效版本
        assert!(neoforge_version_invalid("47.1.82"));
        assert!(neoforge_version_invalid("21.1.0-alpha.1"));
        assert!(!neoforge_version_invalid("21.1.65"));

        // OptiFine 真实版本名
        assert_eq!(
            optifine_real_version("1.20.6 J1 pre18", "1.20.6"),
            "J1 pre18"
        );
        assert_eq!(optifine_real_version("HD U I6", "1.20.1"), "HD U I6");

        // Forge HTML MD5：取标记之后第一处；标记缺失按整串找（同 vendored）
        let html = "installer.jar <strong>MD5:</strong> abc123 </td> universal.zip <strong>MD5:</strong> def456 </td>";
        assert_eq!(
            forge_html_md5(html, "installer.jar").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            forge_html_md5(html, "universal.zip").as_deref(),
            Some("def456")
        );
        assert_eq!(
            forge_html_md5(html, "client.zip").as_deref(),
            Some("abc123")
        );
        assert_eq!(forge_html_md5("no hash", "installer.jar"), None);
    }

    #[test]
    fn loader_install_seams_28_32() {
        // Cleanroom 安装器链接
        assert_eq!(
            cleanroom_installer_url("0.4.2-alpha"),
            "https://hmcl-dev.github.io/metadata/cleanroom/files/cleanroom-0.4.2-alpha-installer.jar"
        );

        // OptiFine 官网：普通版 / .0 版 / preview / N/A
        assert_eq!(
            optifine_official_names("OptiFine_1.20.1_HD_U_I6.jar", "18.08.2023", "Forge 47.1.0"),
            (
                "1.20.1 I6".into(),
                "OptiFine_1.20.1_HD_U_I6.jar".into(),
                "1.20.1-OptiFine_HD_U_I6".into(),
                "1.20.1".into(),
                "2023/08/18".into(),
                Some("47.1.0".into()),
                false
            )
        );
        let names = optifine_official_names("preview_OptiFine_1.9.0_HD_U_E7.jar", "2016", "N/A");
        assert_eq!(names.0, "1.9 E7");
        assert_eq!(names.1, "preview_OptiFine_1.9.0_HD_U_E7.jar");
        assert_eq!(names.2, "1.9-OptiFine_HD_U_E7");
        assert_eq!(names.4, "2016");
        assert_eq!(names.5, None);
        assert!(names.6);

        // OptiFine BMCLAPI：display/version/Forge # 去除/pre 判定不分大小写
        assert_eq!(
            optifine_bmcl_names("1.20.1", "HD_U", "I6", Some("Forge #47.1.0")),
            (
                "1.20.1 I6".into(),
                "1.20.1-OptiFine_HD_U_I6".into(),
                Some("47.1.0".into()),
                false
            )
        );
        let names = optifine_bmcl_names("1.21", "HD_U", "J1_pre18", Some("n/a"));
        assert_eq!(names.2, None);
        assert!(names.3);

        // OptiFine adloadx：第一处命中、引号截断、空 f= 跳过找下一处
        assert_eq!(
            optifine_download_url("<a href=\"downloadx?f=OptiFine.jar&x=1\">").as_deref(),
            Some("https://optifine.net/downloadx?f=OptiFine.jar&x=1")
        );
        assert_eq!(
            optifine_download_url("downloadx?f=\" downloadx?f=a.jar'").as_deref(),
            Some("https://optifine.net/downloadx?f=a.jar")
        );
        assert_eq!(optifine_download_url("no link"), None);

        // Forge HTML 元信息：name/branch/time/推荐标签
        let html =
            "<td class=\"download-version\"> 47.2.0 <i class=\"promo-recommended  fa\"></i> \
            forge-1.20.1-47.2.0-1.20.1-installer.jar \
            <td class=\"download-time\" title=\"2023-08-18 10:00:00\">";
        assert_eq!(
            forge_html_version_meta(html),
            Some((
                "47.2.0".into(),
                Some("1.20.1".into()),
                "2023-08-18 10:00:00".into(),
                true
            ))
        );
        // 无分支、无推荐；name 或 time 缺失 -> None 回退 vendored
        let html = "x 14.23.5.2860 forge-14.23.5.2860-installer.jar \"download-time\" title=\"2020-01-01 00:00:00\"";
        assert_eq!(
            forge_html_version_meta(html),
            Some((
                "14.23.5.2860".into(),
                None,
                "2020-01-01 00:00:00".into(),
                false
            ))
        );
        assert_eq!(forge_html_version_meta("no version here"), None);
        assert_eq!(forge_html_version_meta("x 47.2.0 no time"), None);
    }

    #[test]
    fn golden_launch_command_1_20_1() {
        let version = parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        let cmd = build_launch_command(&version, &ctx(), &opts()).unwrap();
        let brand = format!("-Dminecraft.launcher.brand={LAUNCHER_BRAND}");
        let launcher_version =
            format!("-Dminecraft.launcher.version={}", env!("CARGO_PKG_VERSION"));
        let expected = vec![
            "/usr/bin/java".to_string(),
            // osx 专属与 demo 专属 JVM 参数被规则过滤掉；linux 规则命中
            "-Xss1M".to_string(),
            "-Djava.net.preferIPv6Addresses=system".to_string(),
            "-DignoreList=bootstraplauncher,securejarhandler,client-extra".to_string(),
            "-DlibraryDirectory=/data/zynova/games/libraries".to_string(),
            // 未知占位符原样保留
            "-Dsplashscreen_version=${splashscreen_version}".to_string(),
            "-Xms4096M".to_string(),
            "-Xmx4096M".to_string(),
            "-Djava.library.path=/data/zynova/games/instances/test/natives".to_string(),
            brand,
            launcher_version,
            "-cp".to_string(),
            "/data/zynova/games/libraries/com/mojang/logging/1.1.1/logging-1.1.1.jar:/data/zynova/games/versions/1.20.1/1.20.1.jar".to_string(),
            "-Dtest.flag=1".to_string(),
            "net.minecraft.client.main.Main".to_string(),
            // 标准游戏参数块
            "--username".to_string(),
            "Steve".to_string(),
            "--version".to_string(),
            "1.20.1".to_string(),
            "--gameDir".to_string(),
            "/data/zynova/games/instances/test/.minecraft".to_string(),
            "--assetsDir".to_string(),
            "/data/zynova/games/assets".to_string(),
            "--assetIndex".to_string(),
            "5".to_string(),
            "--uuid".to_string(),
            "b0be9f0a-3a1e-4b7e-9c8d-1234567890ab".to_string(),
            "--accessToken".to_string(),
            "token123".to_string(),
            "--clientId".to_string(),
            "client-id-1".to_string(),
            "--xuid".to_string(),
            "xuid258".to_string(),
            "--userType".to_string(),
            "msa".to_string(),
            "--versionType".to_string(),
            "release".to_string(),
        ];
        assert_eq!(cmd, expected);
    }

    #[test]
    fn custom_resolution_appends_extra_game_args() {
        let version = parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        let mut o = opts();
        o.features.insert("has_custom_resolution".into(), true);
        o.resolution = Some((1280, 720));
        let cmd = build_launch_command(&version, &ctx(), &o).unwrap();
        let tail: Vec<String> = cmd[cmd.len() - 4..].to_vec();
        assert_eq!(tail, vec!["--width", "1280", "--height", "720"]);
        // demo 特性未开启：--demo 不应出现
        assert!(!cmd.iter().any(|a| a == "--demo"));
    }

    #[test]
    fn legacy_minecraft_arguments_are_substituted() {
        let version = parse_version_json(test_fixtures::VERSION_LEGACY).unwrap();
        let mut c = ctx();
        c.version = "1.8.9".to_string();
        let cmd = build_launch_command(&version, &c, &opts()).unwrap();
        // 找到 mainClass 之后的部分
        let pos = cmd
            .iter()
            .position(|a| a == "net.minecraft.client.main.Main")
            .unwrap();
        let game = &cmd[pos + 1..];
        assert!(game.contains(&"Steve".to_string()));
        assert!(game.contains(&"1.8.9".to_string()));
        // ${auth_uuid} 不带连字符
        assert!(game.contains(&"b0be9f0a3a1e4b7e9c8d1234567890ab".to_string()));
        assert!(game.contains(&"--versionType".to_string()));
        // 标准块不会与 legacy 参数重复出现
        assert_eq!(game.iter().filter(|a| *a == "--username").count(), 1);
    }

    #[test]
    fn version_falls_back_to_json_id_and_missing_main_class_errors() {
        let version = parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        let mut c = ctx();
        c.version = String::new();
        let cmd = build_launch_command(&version, &c, &opts()).unwrap();
        assert!(cmd.contains(&"--version".to_string()));
        let pos = cmd.iter().position(|a| a == "--version").unwrap();
        assert_eq!(cmd[pos + 1], "1.20.1");

        let broken = parse_version_json(r#"{"id":"broken","mainClass":""}"#).unwrap();
        assert!(build_launch_command(&broken, &ctx(), &opts()).is_err());
    }

    #[test]
    fn substitute_vars_basics() {
        let version = parse_version_json(test_fixtures::VERSION_1_20_1).unwrap();
        let c = ctx();
        let o = opts();
        let resolve = |name: &str| game_var(name, &version, &c, &o, "1.20.1");
        assert_eq!(
            substitute_vars(
                "hi ${auth_player_name} v${version_name} ${unknown} 100%",
                &resolve
            ),
            "hi Steve v1.20.1 ${unknown} 100%"
        );
        // 中文与嵌套大括号安全
        assert_eq!(
            substitute_vars("玩家${auth_player_name}呢", &resolve),
            "玩家Steve呢"
        );
        assert_eq!(substitute_vars("${", &resolve), "${");
    }

    #[tokio::test]
    async fn empty_command_rejected_by_spawn() {
        // 空命令在起进程之前就被拒绝
        let tmp = std::env::temp_dir().join(format!("zynova-game-empty-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let err = spawn(&[], &tmp).await.unwrap_err();
        assert!(err.to_string().contains("启动命令为空"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compare_semantic_version_matches_vendored_semantics() {
        assert_eq!(compare_semantic_version("0.15.11", "0.15.11"), 0);
        assert_eq!(compare_semantic_version("0.15.10", "0.15.11"), -1);
        assert_eq!(compare_semantic_version("0.16.0", "0.15.11"), 1);
        assert_eq!(compare_semantic_version("1.20", "1.20.0"), 0);
        assert_eq!(compare_semantic_version("1.20.1", "1.20"), 1);
        assert_eq!(compare_semantic_version("0.15.11-beta.1", "0.15.11"), 0);
        assert_eq!(compare_semantic_version("1.0+build", "1.0"), 0);
        assert_eq!(compare_semantic_version("1.x.3", "1.0.3"), 0);
        assert_eq!(compare_semantic_version("", "0.0.1"), -1);
    }

    #[test]
    fn lwjgl_jar_order_matches_vendored_semantics() {
        assert_eq!(lwjgl_jar_order("lwjgl.jar", "3.3.3"), 0);
        assert_eq!(
            lwjgl_jar_order("lwjgl-3.3.3-merged-modules.jar", "3.3.3"),
            1
        );
        assert_eq!(
            lwjgl_jar_order("lwjgl-3.4.1-merged-modules.jar", "3.3.3"),
            2
        );
        assert_eq!(lwjgl_jar_order("lwjgl-glfw.jar", "3.3.3"), 2);
        assert_eq!(lwjgl_jar_order("lwjgl-lwjglx.jar", "3.3.3"), 3);
        assert_eq!(lwjgl_jar_order("", "3.3.3"), 2);
    }

    #[test]
    fn java_major_version_matches_vendored_semantics() {
        assert_eq!(java_major_version("1.8.0_402"), 8);
        assert_eq!(java_major_version("17.0.9"), 17);
        assert_eq!(java_major_version("21"), 21);
        assert_eq!(java_major_version("25.0.1"), 25);
        assert_eq!(java_major_version("1"), 0);
        assert_eq!(java_major_version(""), 0);
        assert_eq!(java_major_version("abc"), 0);
    }

    #[test]
    fn split_launch_args_matches_vendored_semantics() {
        assert_eq!(split_launch_args("-Xmx2G -Xms512M"), ["-Xmx2G", "-Xms512M"]);
        assert_eq!(split_launch_args("  a  b "), ["a", "b"]);
        assert_eq!(split_launch_args(""), Vec::<String>::new());
        assert_eq!(split_launch_args("   "), Vec::<String>::new());
        assert_eq!(split_launch_args("single"), ["single"]);
    }

    #[test]
    fn module_path_entries_matches_vendored_semantics() {
        let args: Vec<String> = [
            "-p",
            "a.jar:b.jar",
            "--module-path",
            "c.jar",
            "--module-path=d.jar::e.jar",
            "-Xmx2G",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            module_path_entries(&args),
            ["a.jar", "b.jar", "c.jar", "d.jar", "e.jar"]
        );
        assert_eq!(
            module_path_entries(&["-p".to_string()]),
            Vec::<String>::new()
        );
        assert_eq!(module_path_entries(&[]), Vec::<String>::new());
    }

    #[test]
    fn base64_intrinsics_matches_vendored_semantics() {
        assert!(should_disable_base64_intrinsics(
            Some("x86_64"),
            17,
            Some("17.0.10")
        ));
        assert!(!should_disable_base64_intrinsics(
            Some("x86_64"),
            17,
            Some("17.0.5")
        ));
        assert!(!should_disable_base64_intrinsics(
            Some("x86_64"),
            17,
            Some("17.0.21.1")
        ));
        assert!(should_disable_base64_intrinsics(Some("amd64"), 22, None));
        assert!(!should_disable_base64_intrinsics(
            Some("aarch64"),
            21,
            Some("21.0.1")
        ));
        assert!(!should_disable_base64_intrinsics(None, 21, Some("21.0.1")));
        assert!(!should_disable_base64_intrinsics(
            Some("x86_64"),
            8,
            Some("1.8.0_442")
        ));
        assert!(should_disable_base64_intrinsics(
            Some("x86_64"),
            25,
            Some("25.0.5")
        ));
        assert!(!should_disable_base64_intrinsics(
            Some("x86_64"),
            25,
            Some("25.0.5.1")
        ));
    }

    #[test]
    fn parse_mc_options_matches_vendored_semantics() {
        assert_eq!(
            parse_mc_options("lang:zh_cn\n:keyless\nnope\nkey:a:b\nlang:en_us"),
            [
                ("lang".into(), "en_us".into()),
                ("key".into(), "a:b".into())
            ]
        );
        assert_eq!(parse_mc_options(""), Vec::<(String, String)>::new());
    }

    /// 构造最小 module-info.class：常量池含 Long 双槽位，字段/方法表
    /// 各一项（带属性），类级属性里 Module 前还有一个无关属性要跳过。
    fn module_info_bytes(with_module_attr: bool) -> Vec<u8> {
        fn u16s(v: &mut Vec<u8>, n: u16) {
            v.extend_from_slice(&n.to_be_bytes());
        }
        fn utf8(v: &mut Vec<u8>, s: &str) {
            v.push(1);
            u16s(v, s.len() as u16);
            v.extend_from_slice(s.as_bytes());
        }
        let mut b = Vec::new();
        b.extend_from_slice(&0xCAFE_BABEu32.to_be_bytes());
        u16s(&mut b, 0); // minor
        u16s(&mut b, 61); // major (Java 17)
        u16s(&mut b, 8); // constant_pool_count（槽位 1..=7）
        utf8(&mut b, "Module"); // #1
        utf8(&mut b, "com.example.mod"); // #2
        b.push(19);
        u16s(&mut b, 2); // #3 CONSTANT_Module -> #2
        b.push(5);
        b.extend_from_slice(&42i64.to_be_bytes()); // #4 Long，占 #4/#5
        utf8(&mut b, "module-info"); // #6
        b.push(7);
        u16s(&mut b, 6); // #7 CONSTANT_Class -> #6
        u16s(&mut b, 0x8000); // access_flags (ACC_MODULE)
        u16s(&mut b, 7); // this_class
        u16s(&mut b, 0); // super_class
        u16s(&mut b, 0); // interfaces
        u16s(&mut b, 1); // fields
        u16s(&mut b, 0);
        u16s(&mut b, 6);
        u16s(&mut b, 6);
        u16s(&mut b, 1); // 字段属性
        u16s(&mut b, 6);
        b.extend_from_slice(&3u32.to_be_bytes());
        b.extend_from_slice(&[1, 2, 3]);
        u16s(&mut b, 1); // methods
        u16s(&mut b, 0);
        u16s(&mut b, 6);
        u16s(&mut b, 6);
        u16s(&mut b, 0); // 方法属性
        if with_module_attr {
            u16s(&mut b, 2); // 类级属性
            u16s(&mut b, 6); // 无关属性，先跳过
            b.extend_from_slice(&2u32.to_be_bytes());
            b.extend_from_slice(&[9, 9]);
            u16s(&mut b, 1); // "Module"
            b.extend_from_slice(&6u32.to_be_bytes());
            u16s(&mut b, 3); // module_name_index -> #3
            u16s(&mut b, 0); // module_flags
            u16s(&mut b, 0); // requires_count
        } else {
            u16s(&mut b, 0);
        }
        b
    }

    #[test]
    fn module_name_from_class_matches_vendored_semantics() {
        let bytes = module_info_bytes(true);
        assert_eq!(
            module_name_from_class(&bytes).as_deref(),
            Some("com.example.mod")
        );
        // 无 Module 属性
        assert_eq!(module_name_from_class(&module_info_bytes(false)), None);
        // 魔数不对
        let mut bad_magic = bytes.clone();
        bad_magic[0] = 0;
        assert_eq!(module_name_from_class(&bad_magic), None);
        // 未知常量池标签（第一个常量池项在偏移 10）
        let mut bad_tag = bytes.clone();
        bad_tag[10] = 99;
        assert_eq!(module_name_from_class(&bad_tag), None);
        // 截断到读出 module_name_index 之前都不 panic 且返回空；
        // 与 vendored 一致，读到模块名即返回，其后截断不影响结果
        for end in 0..bytes.len() - 4 {
            assert_eq!(module_name_from_class(&bytes[..end]), None, "截断到 {end}");
        }
        assert_eq!(
            module_name_from_class(&bytes[..bytes.len() - 4]).as_deref(),
            Some("com.example.mod")
        );
        assert_eq!(module_name_from_class(&[]), None);
    }

    #[test]
    fn insert_json_values_matches_vendored_semantics() {
        let pairs: Vec<(String, String)> = [
            ("auth_player_name", "Steve"),
            ("game_directory", "/data/.minecraft"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let args: Vec<String> = [
            "--username",
            "${auth_player_name}",
            "--gameDir=${game_directory}",
            "${unknown}",
            "${auth_player_name}/${auth_player_name}",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            insert_json_values(&args, &pairs),
            [
                "--username",
                "Steve",
                "--gameDir=/data/.minecraft",
                "${unknown}",
                "Steve/Steve",
            ]
        );
        // 值里再含占位符：顺序决定结果（先替换 a 时 ${b} 会被后续 b 展开）
        let a_first: Vec<(String, String)> =
            vec![("a".into(), "${b}".into()), ("b".into(), "X".into())];
        let b_first: Vec<(String, String)> =
            vec![("b".into(), "X".into()), ("a".into(), "${b}".into())];
        assert_eq!(insert_json_values(&["${a}".into()], &a_first), ["X"]);
        assert_eq!(insert_json_values(&["${a}".into()], &b_first), ["${b}"]);
        // 空参数表 / 空键值对
        assert_eq!(insert_json_values(&[], &pairs), Vec::<String>::new());
        assert_eq!(insert_json_values(&args[..1], &[]), ["--username"]);
    }

    #[test]
    fn split_preserving_quotes_matches_vendored_semantics() {
        // 引号内空格不拆，引号本身不进结果
        assert_eq!(
            split_preserving_quotes("-Xmx2G \"-Dname=a b\" -Xms512M", ' '),
            ["-Xmx2G", "-Dname=a b", "-Xms512M"]
        );
        // 转义引号不切换状态，反斜杠与引号都留在结果里
        assert_eq!(split_preserving_quotes("a\\\"b c", ' '), ["a\\\"b", "c"]);
        // 逗号分隔模式：空格不再是分隔符，引号内逗号不拆
        assert_eq!(
            split_preserving_quotes("a b,\"c,d\",e", ','),
            ["a b", "c,d", "e"]
        );
        // 连续空白 / 首尾空白不产生空段；未闭合引号整段保留
        assert_eq!(
            split_preserving_quotes("  a\t\tb\n c ", ' '),
            ["a", "b", "c"]
        );
        assert_eq!(split_preserving_quotes("\"abc def", ' '), ["abc def"]);
        assert_eq!(split_preserving_quotes("", ' '), Vec::<String>::new());
        assert_eq!(split_preserving_quotes("   ", ' '), Vec::<String>::new());
        assert_eq!(split_preserving_quotes("\"\"", ' '), Vec::<String>::new());
        // Kotlin Char.isWhitespace 与 Rust char::is_whitespace 的差异钉住：
        // U+001C 在 Kotlin 算空白（拆），U+0085 不算（不拆），U+00A0 算（拆）
        assert_eq!(split_preserving_quotes("a\u{001C}b", ' '), ["a", "b"]);
        assert_eq!(split_preserving_quotes("a\u{0085}b", ' '), ["a\u{0085}b"]);
        assert_eq!(split_preserving_quotes("a\u{00A0}b", ' '), ["a", "b"]);
    }

    #[test]
    fn detect_lwjgl_version_matches_vendored_semantics() {
        // 常见坐标：3.3.3→333、3.4.1→341、LWJGL2 的 2.9.9→299
        assert_eq!(detect_lwjgl_version(["org.lwjgl:lwjgl:3.3.3"]), 333);
        assert_eq!(detect_lwjgl_version(["org.lwjgl:lwjgl:3.4.1"]), 341);
        assert_eq!(detect_lwjgl_version(["org.lwjgl.lwjgl:lwjgl:2.9.9"]), 299);
        // 混在其他库里也能找到，取第一个命中
        assert_eq!(
            detect_lwjgl_version([
                "com.mojang:logging:1.1.1",
                "org.lwjgl:lwjgl-glfw:3.3.3",
                "org.lwjgl:lwjgl:3.3.2",
            ]),
            332
        );
        // 后缀分类器不影响版本段解析
        assert_eq!(
            detect_lwjgl_version(["org.lwjgl:lwjgl:3.3.3:natives-linux"]),
            333
        );
        // 越界/无法解析跳过继续找；全无命中返回 0
        assert_eq!(
            detect_lwjgl_version(["org.lwjgl:lwjgl:3.3.3.3", "org.lwjgl:lwjgl:3.4.0"]),
            340
        );
        assert_eq!(detect_lwjgl_version(["org.lwjgl:lwjgl:"]), 0);
        assert_eq!(detect_lwjgl_version(["com.mojang:logging:1.1.1"]), 0);
        assert_eq!(detect_lwjgl_version([] as [&str; 0]), 0);
        // 组件目录分界
        assert_eq!(lwjgl_version_dir(341), "3.4.1");
        assert_eq!(lwjgl_version_dir(340), "3.3.3");
        assert_eq!(lwjgl_version_dir(299), "3.3.3");
        assert_eq!(lwjgl_version_dir(0), "3.3.3");
    }

    #[test]
    fn library_path_matches_vendored_semantics() {
        // 标准坐标：group 点号转路径
        assert_eq!(
            library_path("org.lwjgl:lwjgl:3.3.3", None).as_deref(),
            Some("org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar")
        );
        // 带 base 与 classifier
        assert_eq!(
            library_path(
                "com.mojang:logging:1.1.1:natives-linux",
                Some("/data/.minecraft")
            )
            .as_deref(),
            Some("/data/.minecraft/libraries/com/mojang/logging/1.1.1/logging-1.1.1-natives-linux.jar")
        );
        // 空 classifier 不加后缀；多余段忽略（与原逻辑 getOrNull(3) 一致）
        assert_eq!(
            library_path("a.b:c:1.0:", None).as_deref(),
            Some("a/b/c/1.0/c-1.0.jar")
        );
        assert_eq!(
            library_path("a.b:c:1.0:cls:extra", None).as_deref(),
            Some("a/b/c/1.0/c-1.0-cls.jar")
        );
        // 段数不足 / OptiFine 特殊库回退 vendored
        assert_eq!(library_path("a.b:c", None), None);
        assert_eq!(library_path("optifine:OptiFine:1.20.1_HD_U_I6", None), None);
        // 非 1. 开头的 OptiFine 走标准路径（与原 isOptiFineLibrary 一致）
        assert_eq!(
            library_path("optifine:OptiFine:2.0", None).as_deref(),
            Some("optifine/OptiFine/2.0/OptiFine-2.0.jar")
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn spawn_echo_process() {
        let tmp = std::env::temp_dir().join(format!("zynova-game-spawn-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let command = vec!["/bin/echo".to_string(), "zynova-spawn-ok".to_string()];
        let status = spawn(&command, &tmp).await.unwrap();
        assert!(status.success());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
