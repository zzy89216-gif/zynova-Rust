// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-game：Minecraft 版本与游戏管理模块。
//!
//! 职责与模块划分：
//! - [`manifest`]：官方版本清单（version_manifest_v2）拉取 / 解析 +
//!   BMCLAPI 镜像 URL 重写；
//! - [`version_json`]：版本 JSON 强类型模型（serde 全宽容）；
//! - [`rules`]：平台（linux/android → linux，aarch64/x86_64）与特性规则求值；
//! - [`libraries`]：有效库过滤、natives 分类器选择（linux-arm64 优先）、
//!   classpath 组装与 natives 解包任务；
//! - [`assets`]：资产索引解析与资产下载任务（落盘 `objects/<前2位>/<hash>`）；
//! - [`instance`]：游戏实例管理（目录结构、`config.json`、instances 表、
//!   最近游玩时间）；
//! - [`java`]：Java 运行时发现、`java -version` 主版本解析、Adoptium JRE
//!   下载计划（SHA-256 校验 + tar.gz 解包）；
//! - [`launch`]：启动命令构建（纯函数）与真实进程启动。
//!
//! 下载任务统一产出 [`zynova_download::TaskSpec`]，由上层交给下载引擎执行；
//! 实例数据写入 [`zynova_storage::Database`] 的 instances 表。
//!
//! Android 平台说明：JRE 由原生桥接层提供（[`java::plan_adoptium_install`]
//! 在 Android 下返回明确错误），游戏进程启动也由桥接层负责（
//! [`launch::spawn`] 面向桌面平台，桥接层可复用构建好的命令向量）。

#![forbid(unsafe_code)]

pub mod assets;
pub mod instance;
pub mod java;
pub mod launch;
pub mod libraries;
pub mod manifest;
pub mod rules;
pub mod version_json;

pub use instance::{InstanceConfig, InstanceManager, Resolution};
pub use launch::{LaunchContext, LaunchOptions};
pub use manifest::{VersionEntry, VersionManifest, VersionType};
pub use version_json::VersionJson;

/// 测试共用 fixture（内嵌，不联网）。
#[cfg(test)]
pub(crate) mod test_fixtures {
    /// 1.20.1 官方版本 JSON（节选：arguments / assetIndex / downloads / libraries，
    /// 含未知字段以验证宽容解析）。
    pub const VERSION_1_20_1: &str = r#"{
        "id": "1.20.1",
        "type": "release",
        "releaseTime": "2023-06-12T13:25:51+00:00",
        "time": "2023-06-12T13:28:44+00:00",
        "mainClass": "net.minecraft.client.main.Main",
        "unknownFutureField": {"a": [1, 2, 3], "b": null},
        "arguments": {
            "game": [
                "--username", "${auth_player_name}",
                "--version", "${version_name}",
                "--gameDir", "${game_directory}",
                "--assetsDir", "${assets_root}",
                "--assetIndex", "${assets_index_name}",
                "--uuid", "${auth_uuid}",
                "--accessToken", "${auth_access_token}",
                "--clientId", "${clientid}",
                "--xuid", "${auth_xuid}",
                "--userType", "${user_type}",
                "--versionType", "${version_type}",
                {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "--demo"},
                {"rules": [{"action": "allow", "features": {"has_custom_resolution": true}}],
                 "value": ["--width", "${resolution_width}", "--height", "${resolution_height}"]}
            ],
            "jvm": [
                {"rules": [{"action": "allow", "os": {"name": "osx"}}], "value": "-XstartOnFirstThread"},
                {"rules": [{"action": "allow", "os": {"name": "linux"}}], "value": "-Xss1M"},
                {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "-Ddemo.mode=true"},
                "-Djava.net.preferIPv6Addresses=system",
                "-DignoreList=bootstraplauncher,securejarhandler,client-extra",
                "-DlibraryDirectory=${library_directory}",
                "-Dsplashscreen_version=${splashscreen_version}"
            ]
        },
        "assetIndex": {
            "id": "5",
            "sha1": "4046abb2677b6e2d1c2a2b7d0e4f5f6a7b8c9d0e",
            "size": 384913,
            "totalSize": 370864222,
            "url": "https://piston-meta.mojang.com/v1/packages/4046abb2677b6e2d1c2a2b7d0e4f5f6a7b8c9d0e/5.json"
        },
        "assets": "5",
        "downloads": {
            "client": {"sha1": "0aa273f125224b8a1a8f6f4f0f3b8e6a5f4c3b2a", "size": 21564395,
                       "url": "https://piston-data.mojang.com/v1/objects/0aa273f125224b8a1a8f6f4f0f3b8e6a5f4c3b2a/client.jar"},
            "client_mappings": {"sha1": "aa", "size": 1, "url": "https://piston-data.mojang.com/v1/objects/aa/client.txt"},
            "server": {"sha1": "bb", "size": 2, "url": "https://piston-data.mojang.com/v1/objects/bb/server.jar"},
            "server_mappings": {"sha1": "cc", "size": 3, "url": "https://piston-data.mojang.com/v1/objects/cc/server.txt"}
        },
        "javaVersion": {"component": "java-runtime-gamma", "majorVersion": 17},
        "libraries": [
            {"name": "com.mojang:logging:1.1.1",
             "downloads": {"artifact": {"path": "com/mojang/logging/1.1.1/logging-1.1.1.jar",
                                        "url": "https://libraries.minecraft.net/com/mojang/logging/1.1.1/logging-1.1.1.jar",
                                        "sha1": "aaa111", "size": 100}}},
            {"name": "org.lwjgl:lwjgl:3.3.1",
             "natives": {"linux": "natives-linux"},
             "downloads": {
                "artifact": {"path": "org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1.jar",
                             "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1.jar",
                             "sha1": "bbb222", "size": 700},
                "classifiers": {
                    "natives-linux": {"path": "org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux.jar",
                                      "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux.jar",
                                      "sha1": "ccc333", "size": 800},
                    "natives-linux-arm64": {"path": "org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux-arm64.jar",
                                            "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-linux-arm64.jar",
                                            "sha1": "ddd444", "size": 810}}}},
            {"name": "com.example.only32:lib:1.0",
             "natives": {"linux": "natives-linux"},
             "downloads": {
                "artifact": {"path": "com/example/only32/lib/1.0/lib-1.0.jar",
                             "url": "https://libraries.minecraft.net/com/example/only32/lib/1.0/lib-1.0.jar",
                             "sha1": "eee555", "size": 10},
                "classifiers": {"natives-linux": {"path": "com/example/only32/lib/1.0/lib-1.0-natives-linux.jar",
                                                  "url": "https://libraries.minecraft.net/com/example/only32/lib/1.0/lib-1.0-natives-linux.jar",
                                                  "sha1": "fff666", "size": 5}}}},
            {"name": "net.fabricmc:fabric-loader:0.14.21",
             "rules": [{"action": "disallow", "os": {"name": "linux"}}],
             "downloads": {"artifact": {"path": "net/fabricmc/fabric-loader/0.14.21/fabric-loader-0.14.21.jar",
                                        "url": "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.14.21/fabric-loader-0.14.21.jar",
                                        "sha1": "aaa777", "size": 300}}}
        ]
    }"#;

    /// 老版本（minecraftArguments 风格）版本 JSON。
    pub const VERSION_LEGACY: &str = r#"{
        "id": "1.8.9",
        "type": "release",
        "releaseTime": "2015-12-09T13:24:39+00:00",
        "mainClass": "net.minecraft.client.main.Main",
        "minecraftArguments": "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --assetsDir ${assets_root} --assetIndex ${assets_index_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} --userType ${user_type} --versionType ${version_type}",
        "assets": "1.8",
        "libraries": []
    }"#;

    /// 版本清单（version_manifest_v2）节选。
    pub const MANIFEST: &str = r#"{
        "latest": {"release": "1.20.1", "snapshot": "23w31a"},
        "versions": [
            {"id": "1.20.1", "type": "release",
             "url": "https://piston-meta.mojang.com/v1/packages/aa/xxx/1.20.1.json",
             "time": "2023-06-12T13:28:44+00:00", "releaseTime": "2023-06-12T13:25:51+00:00",
             "sha1": "abc", "complianceLevel": 1},
            {"id": "23w31a", "type": "snapshot",
             "url": "https://piston-meta.mojang.com/v1/packages/bb/yyy/23w31a.json",
             "releaseTime": "2023-08-01T10:00:00+00:00"},
            {"id": "b1.7.3", "type": "old_beta",
             "url": "https://piston-meta.mojang.com/v1/packages/cc/zzz/b1.7.3.json",
             "releaseTime": "2011-07-08T00:00:00+02:00"}
        ]
    }"#;

    /// 资产索引节选（两个逻辑路径共享同一 hash，用于去重断言）。
    pub const ASSET_INDEX: &str = r#"{
        "map_to_resources": false,
        "objects": {
            "minecraft/sounds/random/click.ogg": {"hash": "9ea1b80ddb116f0355d5f9107ba8c6c4d20b44f5", "size": 3784},
            "pack.mcmeta": {"hash": "9ea1b80ddb116f0355d5f9107ba8c6c4d20b44f5", "size": 3784},
            "icons/icon_16x16.png": {"hash": "aa33f3106a5285f9c56d1cd72a99d48a0e63421e", "size": 1024}
        }
    }"#;

    /// Adoptium API 响应节选（第一个是 linux tar.gz，第二个是干扰项 zip）。
    pub const ADOPTIUM_RESPONSE: &str = r#"[
        {"binary": {"package": {"name": "OpenJDK17U-jre_aarch64_linux_hotspot_17.0.9_9.tar.gz",
                                "link": "https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.9%2B9/OpenJDK17U-jre_aarch64_linux_hotspot_17.0.9_9.tar.gz",
                                "sha256": "3d9aa2a1a1a2b2b3c3c4d4d5e5e6f6f7a7b8c8d9e0f1a2b3c4d5e6f7a8b9c0d1",
                                "size": 45000000}},
         "release_name": "jdk-17.0.9+9",
         "version_data": {"major": 17, "minor": 0, "patch": 9}},
        {"binary": {"package": {"name": "wrong.zip", "link": "https://example.com/wrong.zip",
                                "sha256": "ff", "size": 1}},
         "release_name": "zip-only"}
    ]"#;
}
