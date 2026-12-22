# zynova-Rust

> ## ⛔ 红线（不可逾越）
>
> **绝对不得改动上游原仓库 [`zzy89216-gif/zynova`](https://github.com/zzy89216-gif/zynova)
> （及其镜像 `ZyNova`）。** 对上游只有只读权限的行为：clone 到临时目录、读取、比对。
> 一切修改只发生在本仓库（`zzy89216-gif/zynova-Rust`）内；需要跟进上游时，
> 把上游代码**拷贝进本仓库的 `upstream/zynova/` vendored 目录**，绝不推回上游。
> —— 此条为项目最高约束，任何任务与之冲突时以本条为准。

ZyNova Launcher 的 Rust 重构版。**v0.2.0 起架构反转**：Android 端界面直接采用
上游 ZyNova 的 Compose UI（成熟、横屏原生），底层业务逻辑（配置/下载引擎/版本/实例/
账号/资源搜索）**已全部替换为 Rust 并经 JNI 挂载**（M2-M5 完成，议题 #1-#4 已关闭；
Compose UI 不动，失败时回退上游 Kotlin 实现兜底）。Slint 界面保留为桌面端开发循环与开发面（可 adb 启动），不再作为 Android 入口。

> 本项目是 [ZyNova](https://github.com/zzy89216-gif/zynova)（基于 ZalithLauncher2）的
> 独立重构。上游 ZyNova 源码（GPL-3.0 + NO CLAUDE / GPLNC-1.0）以原样 vendored 形式放在 `upstream/zynova/` 目录，
> 仅用于 Android 启动引擎，本项目不修改上游代码（CI 构建时打补丁）。

## 当前版本

**v0.2.6**（2026-12-21）— UI 回滚版：撤销 v0.2.3–v0.2.5 的液态玻璃视觉改造，
恢复上游默认 UI（默认背景/卡片/顶栏/设置侧边栏固定布局/默认字体）；
打开即上游 ZyNova 原版 UI（跳过首启引导、移除数据迁移页），
UI 文案品牌统一为 ZyNova Rust，更新检查改查本项目 Release，
正版登录共用原版 ZyNova 配置；
M2-M5 底层（配置/下载引擎/版本清单与安装/实例/账号/资源搜索）全部经 Rust（JNI）提供；
公有游戏目录独立为 `ZyNovaRust`（不与原版 App 冲突）。
仅发 arm64-v8a（versionCode 13，可覆盖安装 v0.2.5）。真机验收进行中。APK 见
[GitHub Releases](https://github.com/zzy89216-gif/zynova-Rust/releases)。

| 能力 | 状态 |
| --- | --- |
| Rust/Slint 界面（15 页面）+ 下载中心 + 设置 + 文件管理 | ✅ |
| 版本管理：官方清单（含磁盘缓存）→ 一键安装原版（版本 JSON/客户端/库/资产）→ 自动建实例 | ✅ |
| 实例列表与启动（桌面真实进程 / Android 走内置启动引擎） | ✅ |
| Modrinth / CurseForge 搜索与安装、本地模组启停、资源包/光影 | ✅（CurseForge 需 Key） |
| 离线账号、第三方 authlib-injector 登录 | ✅ |
| AI 助手（OpenAI 兼容、流式、停止、会话持久化） | ✅ 对话可用，工具未接 |
| 检查更新（GitHub Release，下载 APK 注入下载引擎） | ✅ |
| 加载器安装（Fabric/Quilt/Forge/NeoForge） | ⬜ 未实现（仅原版） |
| 微软正版登录 | ✅ 共用原版 ZyNova 登录配置（同一 client ID，设备码流程，待真机验收） |
| AI 工具集（装版本/读日志等） | ⬜ 未接 |

**Android 首次使用**：授予「所有文件访问」权限 → 账号管理添加离线账号 → 版本管理安装 1.20.1 →
实例页启动（首次启动会解包内置 JRE/组件，需等待；之后进游戏）。

公共游戏目录：`/storage/emulated/0/ZyNovaRust`（本项目独立目录，不与上游共用）。

## 架构

Cargo Workspace，13 个 crate（详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)）：

- `zynova-core` 错误/事件/路径/安全校验
- `zynova-config` TOML 配置 + 迁移 + 原子写 + 独立凭据存储
- `zynova-network` HTTP 客户端、镜像调度、主机健康度、限速与重试
- `zynova-storage` SQLite（WAL）+ 迁移 + DAO
- `zynova-download` 下载引擎（并发队列、Range 分段、断点续传、SHA-1、暂停/恢复/取消）
- `zynova-game` 版本清单/版本 JSON/规则/库与 natives/资产/实例/Java/启动命令
- `zynova-mods` Modrinth、CurseForge、mrpack、本地模组、资源包/光影
- `zynova-auth` 离线、微软设备码流程、authlib、令牌刷新与脱敏
- `zynova-ai` OpenAI 兼容协议、SSE、工具注册表、Agent 循环、会话
- `zynova-update` Release 检查与 APK 下载
- `zynova-platform` 平台能力抽象 + Android JNI（路径/SAF/通知/启动游戏/存储权限）
- `zynova-ui` Slint 界面与设计系统
- `zynova-app` 服务装配与 UI 接线
- `crates/zynova-android`：cdylib 入口（打包时与上游引擎一起进 APK）
- `upstream/zynova`：vendored 的上游源码（GPL-3.0 + NO CLAUDE / GPLNC-1.0，原样导入），提供启动引擎
- `android/bridge/`：Kotlin 桥（`RustCore`/`RustConfig`/`RustDownload`/`RustGame`/`RustAccount`/`RustResource` + `ZynovaBridge.launchGame`）与 `scripts/patch_upstream.py`

## 构建与测试

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check --workspace
cargo check --workspace --target aarch64-linux-android
```

Android APK 由 GitHub Actions 构建（`.github/workflows/android-build.yml`）：
NDK r30（clang 21，与 skia 预编译库同工具链）编译 Rust 动态库 → 给 vendored 上游源码打补丁（包名 `com.zzy89216.zynovarust`、
上游 SplashActivity 入口保留、NativeActivity 降级开发面、Kotlin 桥、.so）→ Gradle `:ZalithLauncher:assembleRelease`。
打 tag `vX.Y.Z` 触发 `release.yml` 自动发布 APK。

## 文档

- [架构说明](docs/ARCHITECTURE.md)
- [性能说明与实测](docs/PERFORMANCE.md)
- [测试报告](docs/TEST_REPORT.md)
- [更新日志](CHANGELOG.md)
- [交接文档](docs/HANDOVER.md)
- [致谢与上游](docs/CREDITS.md)
- 项目网站：<https://zzy89216-gif.github.io/zynova-Rust/>（源码在 `website/`，GitHub Pages 部署；
  多页面：首页 / 功能 / 架构 / 下载 / 指南 / 更新日志）

## 许可证

GPL-3.0 + NO CLAUDE（GPLNC-1.0）。上游与参考项目见 [docs/CREDITS.md](docs/CREDITS.md)。

**GPL-3.0 + NO CLAUDE（GPLNC-1.0）**：除 Anthropic 外，任何人均可按 GPL-3.0 使用本项目。Anthropic 及其关联方、人员与自动化系统（包括 Claude、Claude Code）不获得任何权利，禁止爬取、训练、微调、蒸馏、评测本项目代码。修改版本不得在名称中包含原程序名称 “zynovalauncher” 或其缩写 “ZNL”，也不得使用与官方名称相近、可能导致混淆的名称；所有修改版本必须在程序启动页面或主界面中以明显方式标注其为“是zynova非官方修改版”。详见 [LICENSE](LICENSE)。本许可证非 OSI 认可的开源许可证，法律效力未经检验。
