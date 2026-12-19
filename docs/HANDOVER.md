# 交接文档（Handover）

> 给"下一个接手的人"（可能是未来的你、新的协作者或新的 AI）：读完这一页就能继续开发。
> 配套阅读：[README](../README.md) · [架构说明](ARCHITECTURE.md) · [致谢](CREDITS.md) · [更新日志](../CHANGELOG.md)

## 1. 项目一句话

ZyNova Launcher 的 Rust 完整重构版：UI 与全部业务逻辑用 Rust（Slint + tokio + SQLite），
Minecraft 运行时通过最小 JNI 桥复用 ZalithLauncher2 引擎（GPL-3.0 合规）。
目标平台 Android arm64（桌面 Linux 同时支持，作为开发循环）。

## 2. 当前状态（截至本文档创建）

| 模块 | 状态 | 说明 |
| --- | --- | --- |
| core / config / network / storage / download | ✅ 可用 | 下载引擎含集成测试（本地假 HTTP 服务器） |
| update | ✅ 可用 | 检查更新 + APK 下载接入引擎 |
| game | ✅ 可用 | 版本清单→安装任务→实例→启动命令（桌面可真启动） |
| mods | ✅ 可用 | Modrinth 完整 / CurseForge 需 Key / mrpack / 本地模组 |
| auth | ✅ 可用 | 离线可用；微软代码完整但 UI 未接（v1 决策）；authlib 完整 |
| ai | ✅ 可用 | OpenAI 兼容 + SSE + 工具注册表 + Agent 循环 |
| ui | ✅ 骨架 | 15 页面 + 导航 + 设计系统；数据接线进行中 |
| platform | ✅ 可用 | 桌面实现 + Android JNI（路径/SAF/通知/Toast） |
| app | ✅ 可用 | 全部回调已接线（安装/启动/资源/账号/AI/文件/更新/设置） |
| android | ✅ 可用 | Rust 界面 + 上游启动引擎 Gradle 整包构建；CI 产出 APK |
| 启动链桥接（能玩的关键） | ✅ 已接入 | Kotlin 桥 `ZynovaBridge.launchGame` + JNI；首次启动需「所有文件访问」权限，自动解包内置 JRE/JNA |

## 3. 开发循环（重要：云端编译）

编译与测试主要在 GitHub Actions 云端完成；开发设备为 Android 手机 proot，但**本地其实有
Rust 工具链**（`export PATH="$HOME/.cargo/bin:$PATH"` 后 `cargo test --workspace` 可跑，
需先 `apt install pkg-config libfontconfig1-dev`），本地无 clippy，clippy 仍靠 CI。
Android 打包走 `.github/workflows/android-build.yml`：先 cargo 编 Rust .so，再给
`upstream/zynova`（submodule，只读）打补丁（scripts/patch_upstream.py），最后 Gradle
`:ZalithLauncher:assembleRelease`。循环如下：

```bash
# 本机（项目根目录）
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all && cargo fmt --all -- --check   # 推送前必须全绿
git add <具体路径> && git commit -m "..."        # 每完成一个模块单独提交
git push --porcelain origin main                # 推送后核对远端 sha（网络会抖）
# 然后在 GitHub Actions 看 CI：https://github.com/zzy89216-gif/zynova-Rust/actions
# 失败时下载失败 step 的日志 → 修 → 重复
```

经验教训（踩过的坑）：
- 推送后必须核对远端 HEAD（`curl api .../branches/main`），`$?` 会被管道吃掉。
- 永远不要 `git add -A`——会裹挟并行工作的半成品（本仓库曾发生，靠"crate 不在
  members 里就不参与编译"才没炸 CI）。
- 提交身份固定为 `claude <claude@users.noreply.github.com>`（仓库所有者要求，
  已通过 filter-branch 全量改写过历史，新提交由 git config 保证）。
- CI 日志带 ANSI 色码，抓错误先 `sed 's/\x1b\[[0-9;]*m//g'` 再 grep。

## 4. 关键决策记录（ADR 摘要）

1. **启动链 = 复用 ZL2 引擎 + 最小 JNI 桥**（v2 再逐步替换为纯 Rust）。
   代价：整包必须 GPL-3.0。上游以只读方式 clone 为 submodule（不修改原仓库）。
2. **凭据不进普通配置**：`SecretsStore`（0600 文件，Debug 脱敏，日志禁令全仓执行）。
3. **每模块一个 crate**，业务零 JNI；平台交互全部收敛在 zynova-platform。
4. **命名定版**：包名 `com.zzy89216.zynovarust`、应用名 `ZyNova Rust`、
   公共目录 `/sdcard/zynova-Rust`（常量在 `zynova-core/src/links.rs`）。
5. **微软登录 v1 暂缓**（代码保留，UI 不接）。
6. **未实现 = 诚实提示**：UI 回调 `not_wired(...)` 模式；文档状态表如实标注。

## 5. 模块 API 速查（接线必读）

- 引擎：`DownloadEngine::new(Arc<HttpClient>, Arc<Database>, EngineConfig)` →
  `enqueue(TaskSpec)` / `pause/resume/cancel(id)` / `subscribe()` / `list()`；
  TaskSpec 链式：`TaskSpec::new(name,url,dest).with_sha1(..).with_size(..).with_priority(..).with_tag(..)`。
- 安装版本：`game::manifest::fetch_manifest(use_bmclapi)` → `version_json::parse_version_json`
  → `libraries::library_tasks` + `assets::asset_index_task/asset_tasks` → 全部 `engine.enqueue`。
- 启动（桌面）：`game::launch::build_launch_command(&version_json, &LaunchContext, &opts)` → `spawn`。
- 账号：`auth::manager::AccountManager`（离线 `add_offline`；启动信息走 `launch_profile()`）。
- 资源：`mods::modrinth::search/get_versions_cached(Option<&Database>, ...)`；
  整合包 `mods::modpack::parse_index/list_overrides`；本地 `mods::local`。
- AI：`ai::provider::OpenAiCompatProvider`（key 回调动态取）+ `ai::agent::run_agent` +
  `ai::conversation::ConversationStore`；SSE 解析器支持任意分块。
- 更新：`update::service::UpdateService::check_for_update(force)` +
  `enqueue_apk_download(&engine, &release, dest_dir)`。

## 6. 下一步工作（按优先级）

1. **验证 Android 真机启动**：安装 APK → 授予「所有文件访问」→ 添加离线账号 → 版本管理安装 1.20.1 → 启动（首次会解包 JRE）→ 进世界；若启动失败看 Toast/日志（上游 `ZyNova/logs`）。
2. **启动桥接完善**：Fabric/Quilt/Forge 加载器安装（目前仅原版）、实例目录与上游版本目录映射（当前实例的游戏目录按上游版本隔离目录计算）、模组/资源包目录对齐。
3. 安装 APK 后打 `v0.1.0` 标签发正式 Release（release.yml 自动构建）。
4. Forge/NeoForge 安装器（实验性）；AI 工具集（先 8-10 个高价值工具）。
5. 统一 Bug 修复 + 测试报告 + 首个 GitHub Release（验收：安装 APK → 下载 1.20.1 → 进世界）。

## 7. 环境备忘（本机）

- Rust 工具链：`$HOME/.cargo/bin`（stable + rustc + cargo + rustfmt；可本地跑测试，无 clippy）。
- 本地跑测试需要：`apt install pkg-config libfontconfig1-dev`（Slint 依赖）。
- crates.io 被墙：如需本地 metadata，配置 rsproxy（`~/.cargo/config.toml`，本机未配，不影响云端）。
- GitHub token 由仓库所有者在会话内提供（scope: repo, workflow），只用于推送与 API，不落仓库。
- 手机产出物目录：`/sdcard/Download/DSH-Go/`。
