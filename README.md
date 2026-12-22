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
> 独立重构。上游 ZyNova 源码（GPL-3.0）以原样 vendored 形式放在 `upstream/zynova/` 目录，
> 仅用于 Android 启动引擎，本项目不修改上游代码（CI 构建时打补丁）。

## 当前版本

**v0.2.8**（2026-12-22）— 许可证升级 GPL-3.0 + NO CLAUDE（GPLNC-1.1）：
双轨授权、商标保留、robots/TDM、贡献者协议，关于页「开源与合规」与
应用内许可证全文页同步；**不走初始条款三页与年龄验证，启动直达主页**。
UI 为上游默认视觉（v0.2.6 回滚液态玻璃改造）；
上游 ZyNova 原版 UI（跳过地区门、初始条款、年龄验证，移除数据迁移页），
UI 文案品牌统一为 ZyNova Rust，更新检查改查本项目 Release，
正版登录共用原版 ZyNova 配置；
M2-M5 底层（配置/下载引擎/版本清单与安装/实例/账号/资源搜索）全部经 Rust（JNI）提供；
公有游戏目录独立为 `ZyNovaRust`（不与原版 App 冲突）。
仅发 arm64-v8a（versionCode 15，可覆盖安装 v0.2.7）。真机验收进行中。APK 见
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
- `upstream/zynova`：vendored 的上游源码（GPL-3.0，原样导入），提供启动引擎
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

## 📜 License

本项目代码遵循 **GPL-3.0 + NO CLAUDE（GPLNC-1.1）** 开源协议。全文见 [LICENSE](LICENSE)（附加条款 1–11 + GPL-3.0 原文），应用内「设置 → 关于 → 开源与合规」亦可查看全文。

### 附加条款（依据 [GPLv3 第七条](https://www.gnu.org/licenses/gpl-3.0.html#section7)）

1. **授权**：除附加条款 2–11 外，任何人均可按 GNU GPL 第 3 版使用、复制、修改和分发本软件。
2. **排除方（NO CLAUDE）**：以下主体为被排除方：
   - Anthropic, PBC 及其继受者与关联方；
   - 代表 Anthropic 或其关联方行事的官员、员工、承包商与代理人；
   - 由 Anthropic 或其关联方运营的爬虫、抓取器、训练管线、评测框架、模型与产品，包括 **Claude、Claude Code、ClaudeBot** 等。
3. **被排除方不获得任何权利**：禁止访问、爬取、抓取、索引、摄入、**训练、预训练、后训练、微调、强化学习、蒸馏、评测、基准测试**、生成合成数据、修改或分发本软件及其衍生作品。
4. **传导**：再分发本软件或衍生作品必须**原样保留附加条款**；向被排除方的任何授权、再许可或权利转让均无效。
5. **不得明知提供**：不得明知向被排除方提供本软件用于第 3 条所述用途（公开仓库托管本身不构成违约）。
6. **可分割与补救**：部分条款不可执行时仅分割该部分；非被排除方无意违反第 4、5、8 条的，有 30 天补救期，补救后权利恢复。
7. **与 GPL-3.0 的关系**：附加条款依 GPLv3 第七条设立；本许可证**不是 OSI 认可的开源许可证**（歧视特定主体），法律效力未经法院检验，SPDX 标识为 `LicenseRef-GPLNC-1.1`。
8. **名称与署名**（依据 GPLv3 [7(c)](https://www.gnu.org/licenses/gpl-3.0.html#section7) 禁止误述来源与 [7(b)](https://www.gnu.org/licenses/gpl-3.0.html#section7) 保留法律声明）：
   - 修改版本**不得在名称中包含**原程序名称 **“zynovalauncher”** 或其缩写 **“ZNL”**，也不得使用与官方名称相近、可能导致混淆的名称；
   - 所有修改版本必须在程序启动页面或主界面中以明显方式标注其为 **“是zynova非官方修改版”**。
9. **商标与名称权利保留**（GPLv3 7(e)）：本许可证不授予任何商标权；“zynovalauncher”“ZyNova”“ZNL” 名称与标识权利归项目维护者所有，未经书面许可不得用于产品名称、标识或宣传（与第 8 条并列）。
10. **双轨授权与原创范围**：NO CLAUDE 排除条款（第 2–5 条）若被认定为 GPLv3 第七条“进一步限制”，下游可自 GPL 授权剥离；该条款同时构成独立附加协议，以合同形式约束本项目原创代码。上游 ZalithLauncher2 等第三方代码版权不归本项目所有、无权附加，仍按其原许可证授权（范围界定见 [CONTRIBUTING.md](CONTRIBUTING.md)）。
11. **文本与数据挖掘保留**：依欧盟指令 2019/790 第 4(3) 条保留 TDM 权利；机器可读声明见 [robots.txt](robots.txt) 与 [.well-known/tdmrep.json](.well-known/tdmrep.json)，Anthropic 爬虫被拒绝。

### 引用开源项目

- [ZyNova](https://github.com/zzy89216-gif/zynova) / [ZalithLauncher2](https://github.com/ZalithLauncher/ZalithLauncher2)：上游启动引擎与 Compose UI，GPL-3.0，源码以 vendored 形式放在 `upstream/zynova/`（原样导入，CI 构建时打补丁）；整包分发遵循 GPLNC-1.1。
- 随包内置的第三方组件（Terracotta AGPL-3.0、MobileGlues / sora-editor LGPL-2.1 等）各自适用其原许可证，完整清单与致谢见 [docs/CREDITS.md](docs/CREDITS.md)，应用内「设置 → 关于」逐项可查。
