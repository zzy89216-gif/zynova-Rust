# 交接文档（Handover）

> ## ⛔ 先读红线：绝对不得改动上游原仓库（zzy89216-gif/zynova / ZyNova）。
> 上游只读；同步 = 拷贝进本仓库 vendored 目录；一切推送只到 zynova-Rust。
> 详见根目录 [AGENTS.md](../AGENTS.md)。

> 给"下一个接手的人"（可能是未来的你、新的协作者或新的 AI）：读完这一页就能继续开发。
> 配套阅读：[README](../README.md) · [架构说明](ARCHITECTURE.md) · [致谢](CREDITS.md) · [性能](PERFORMANCE.md) · [测试报告](TEST_REPORT.md) · [更新日志](../CHANGELOG.md)

## 1. 项目一句话

ZyNova Launcher 的 Rust 完整重构版：UI 与全部业务逻辑用 Rust（Slint + tokio + SQLite），
Minecraft 运行时通过最小 JNI 桥复用 ZalithLauncher2 引擎（GPL-3.0 合规，上游源码 vendored 在 `upstream/zynova/`）。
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
| ui | ✅ 可用 | 15 页面 + 导航 + 设计系统 + 数据全部接线 |
| platform | ✅ 可用 | 桌面实现 + Android JNI（路径/SAF/通知/Toast） |
| app | ✅ 可用 | 全部回调已接线（安装/启动/资源/账号/AI/文件/更新/设置） |
| android | ✅ 可用 | Rust 界面 + 上游启动引擎 Gradle 整包构建；CI 产出 APK |
| 启动链桥接（能玩的关键） | ✅ 已接入 | Kotlin 桥 `ZynovaBridge.launchGame` + JNI；首次启动需「所有文件访问」权限，自动解包 components + JRE + JNA；v0.1.3 已发布（v0.1.2 修复 dlopen 崩溃后暴露的目录解析 bug 已修），待真机验收 |

## 3. 开发循环（重要：云端编译）

编译与测试主要在 GitHub Actions 云端完成；开发设备为 Android 手机 proot，但**本地其实有
Rust 工具链**（`export PATH="$HOME/.cargo/bin:$PATH"` 后 `cargo test --workspace` 可跑，
需先 `apt install pkg-config libfontconfig1-dev`），本地无 clippy，clippy 仍靠 CI。
Android 打包走 `.github/workflows/android-build.yml`：先 cargo 编 Rust .so，再给
`upstream/zynova`（vendored 上游源码）打补丁（scripts/patch_upstream.py），最后 Gradle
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
   代价：整包必须 GPL-3.0。上游源码以 vendored 形式放在 `upstream/zynova/`
   （GPL-3.0 原样导入，不修改上游代码；CI 构建时打补丁）。
2. **凭据不进普通配置**：`SecretsStore`（0600 文件，Debug 脱敏，日志禁令全仓执行）。
3. **每模块一个 crate**，业务零 JNI；平台交互全部收敛在 zynova-platform。
4. **命名定版**：包名 `com.zzy89216.zynovarust`、应用名 `ZyNova Rust`、
   公共目录 `/sdcard/zynova-Rust`（常量在 `zynova-core/src/links.rs`）。
5. **微软登录 v1 暂缓**（代码保留，UI 不接）。
6. **失败 = 明确提示**：所有 UI 回调已接真实能力，失败通过 Toast 报告原因（不再有
   "未接线"占位）；文档状态表如实标注未完成项。
7. **游戏目录独立**：公共游戏目录 `/storage/emulated/0/zynova-Rust`，不与上游共用；
   Android 桥接把上游 GamePath 切到本目录。
8. **性能设计**：事件合并刷新、清单/已安装缓存、输入防抖、原地更新模型、设置合并写盘、
   AI 流式节流（见 docs/PERFORMANCE.md）。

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

1. **验证 Android 真机启动（最高优先）**：从 GitHub Releases 安装 `v0.1.3` 的 APK →
   授予「所有文件访问」→ 添加离线账号 → 版本管理安装 1.20.1 → 实例页启动（首次解包
   components/JRE/JNA，需等待）→ 进世界；失败时看 Toast，或 logcat 过滤 `ZYNOVA` /
   `ZynovaBridge`，上游日志在公共目录 `zynova-Rust/logs`（如存在）。
2. **启动桥接完善**：Fabric/Quilt/Forge/NeoForge 安装器；实例目录与上游版本目录对齐
   （目前游戏存档/模组目录以上游版本目录为准）；模组/资源包目录对齐。
3. **AI 工具集**（8-10 个高价值工具：装版本、读日志、改设置等）。
4. **正式签名**：生成 keystore → Actions Secret → release.yml 接入（当前为 CI 调试签名）。
5. 微软登录 UI（可延后）；其它体验优化。

## 7. 环境备忘（本机）

- Rust 工具链：`$HOME/.cargo/bin`（stable + rustc + cargo + rustfmt；可本地跑测试，无 clippy）。
- 本地跑测试需要：`apt install pkg-config libfontconfig1-dev`（Slint 依赖）。
- crates.io 被墙：如需本地 metadata，配置 rsproxy（`~/.cargo/config.toml`，本机未配，不影响云端）。
- GitHub token 由仓库所有者在会话内提供（scope: repo, workflow），只用于推送与 API，不落仓库。
- 手机产出物目录：`/sdcard/Download/DSH-Go/`。
