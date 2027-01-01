# zynova-Rust

> **⚠️ 该项目为实验性项目，不一定会一直更新、一直维护，不推荐使用，仅限于尝鲜使用，并且存在众多 bug。要长期使用请前往隔壁 [zzy89216-gif/ZyNova](https://github.com/zzy89216-gif/ZyNova)。**

> ## ⛔ 红线（不可逾越）
>
> **绝对不得改动上游原仓库 [`zzy89216-gif/zynova`](https://github.com/zzy89216-gif/zynova)
> （及其镜像 `ZyNova`）。** 对上游只有只读权限的行为：clone 到临时目录、读取、比对。
> 一切修改只发生在本仓库（`zzy89216-gif/zynova-Rust`）内；需要跟进上游时，
> 把上游代码**拷贝进本仓库的 `upstream/zynova/` vendored 目录**，绝不推回上游。
> —— 此条为项目最高约束，任何任务与之冲突时以本条为准。

ZyNova 官方 Rust 版，由 ZyNova 官方维护者 zzy 维护，是 ZyNova Launcher 的 Rust 重构版。**v0.2.0 起架构反转**：Android 端界面直接采用
上游 ZyNova 的 Compose UI（成熟、横屏原生），底层业务逻辑（配置/下载引擎/版本/实例/
账号/资源搜索）**已全部替换为 Rust 并经 JNI 挂载**（M2-M5 完成，议题 #1-#4 已关闭；
Compose UI 不动，失败时回退上游 Kotlin 实现兜底）。Slint 界面保留为桌面端开发循环与开发面（可 adb 启动），不再作为 Android 入口。

> 本项目是 [ZyNova](https://github.com/zzy89216-gif/zynova)（基于 ZalithLauncher2）的
> 独立重构。上游 ZyNova 源码（GPL-3.0）以原样 vendored 形式放在 `upstream/zynova/` 目录，
> 仅用于 Android 启动引擎，本项目不修改上游代码（CI 构建时打补丁）。

## 当前版本

> 本 Rust 版当前仍为 v0.2.8，vendored 已于 2027-01-01 同步上游 ZyNova 28.9.5，尚未发新版、未真机验证（上游原版最新正式版已到 28.9.9，vendored 本体尚未整包同步到 28.9.9，仅 Discord 状态修复已单独同步，见下）。启动引擎与加载器安装接缝小块已迁至第三十二块（桥优先、Rust 不可用时回退 vendored），但 Compose UI、启动引擎主体、渲染器与 JRE 仍为 vendored 原版，远未脱离原版。

**v0.2.8**（2026-12-22）— 许可证升级 GPL-3.0 + 第7条 a-f 附加条款：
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
| 加载器安装（Fabric/Quilt/Forge/NeoForge） | ⬜ 安装执行仍为 vendored 原逻辑（接缝小块已迁 Rust 至第三十二块，未真机；目前仅原版可装） |
| Discord 游戏状态（实验性） | ⬜ 已配未发版（SDK 由 CI 注入、同步上游 28.9.9 修复，未真机验证，v0.2.8 下载不含） |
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
- [上游同步记录](docs/UPSTREAM_SYNC.md)
- 项目网站：<https://zzy89216-gif.github.io/zynova-Rust/>（源码在 `website/`，GitHub Pages 部署；
  多页面：首页 / 功能 / 架构 / 下载 / 指南 / 更新日志）

## 📜 License

本项目代码遵循 **GPL-3.0 + 第7条 a-f 附加条款** 开源协议。全文见 [LICENSE](LICENSE)（第7条 a-f 附加条款 + GPL-3.0 原文），应用内「设置 → 关于 → 开源与合规」亦可查看全文。

### 附加条款（依据 [GPLv3 第七条](https://www.gnu.org/licenses/gpl-3.0.html#section7)）

(a) 担保与责任限制：软件按“原样”提供，不附带担保，适用法律允许范围内作者不对使用损害承担责任。
(b) 保留法律声明：分发须保留版权、许可证与作者署名声明。
(c) 禁止歪曲来源：不得误述来源，修改版本须标注与原版不同、不得冒充官方版。
(d) 名称宣传限制：未经许可不得用许可人/作者名称为修改版宣传背书（如实说明来源除外）。
(e) 商标保留：不授予商标权，项目名称与标识权利归维护者。
(f) 赔偿：因你分发或使用产生的第三方索赔与责任由你承担并赔偿许可人（法律禁止的除外）。
附加条款不削减 GPL-3.0 权利；上游与第三方组件保留各自原许可证。

### 引用开源项目

- [ZyNova](https://github.com/zzy89216-gif/zynova) / [ZalithLauncher2](https://github.com/ZalithLauncher/ZalithLauncher2)：上游启动引擎与 Compose UI，GPL-3.0，源码以 vendored 形式放在 `upstream/zynova/`（原样导入，CI 构建时打补丁）；整包分发遵循 GPL-3.0 + 第7条 a-f 附加条款。
- 随包内置的第三方组件（Terracotta AGPL-3.0、MobileGlues / sora-editor LGPL-2.1 等）各自适用其原许可证，完整清单与致谢见 [docs/CREDITS.md](docs/CREDITS.md)，应用内「设置 → 关于」逐项可查。

Discord 游戏状态（实验性，已配未发版）：主界面显示「正在 ZyNova Launcher 发呆」，玩游戏时显示 Playing ZyNova Launcher 与 Minecraft 版本、时长，退出游戏回发呆，按钮跳官网与 GitHub；需手机装 Discord 并登录，服务器地址默认不显示。SDK 不进仓库、由 CI 注入私有资产，未注入的构建功能自动关闭；已同步上游 28.9.9 的跨进程回发呆与图标修复。仍为 v0.2.8 未发新版、未真机验证，当前 v0.2.8 下载不含此功能。
