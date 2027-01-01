# 交接文档（Handover）

> ## ⛔ 先读红线：绝对不得改动上游原仓库（zzy89216-gif/zynova / ZyNova）。
> 上游只读；同步 = 拷贝进本仓库 vendored 目录；一切推送只到 zynova-Rust。
> 详见根目录 [AGENTS.md](../AGENTS.md)。

> 给"下一个接手的人"（可能是未来的你、新的协作者或新的 AI）：读完这一页就能继续开发。
> 配套阅读：[README](../README.md) · [架构说明](ARCHITECTURE.md) · [致谢](CREDITS.md) · [性能](PERFORMANCE.md) · [测试报告](TEST_REPORT.md) · [更新日志](../CHANGELOG.md)

## 1. 项目一句话

ZyNova Launcher 的 Rust 重构版。**v0.2.0 架构反转**：Android 端直接用上游 ZyNova 的
Compose UI（vendored，GPL-3.0；整包分发遵循 GPL-3.0 + 第7条 a-f 附加条款），底层业务逻辑**已全部 Rust 化并经 JNI 暴露**
（M2-M5 完成，议题 #1-#4 已关闭；当前版本仍为 v0.2.8，vendored 已于 2027-01-01 同步上游 ZyNova 28.9.5、尚未发新版，启动引擎与加载器安装接缝小块迁 Rust 至第三十二块（桥优先、回退 vendored），Compose UI、启动引擎主体、渲染器与 JRE 仍为 vendored 原版、远未脱离原版；许可证 GPL-3.0 第7条 a-f 并移除初始条款与年龄验证，启动直达主页，许可证见关于页；UI 为上游默认视觉，待真机验收）。
Slint UI 保留为桌面开发循环。目标平台 Android arm64。

## 2. 当前状态（截至本文档创建）

| 模块 | 状态 | 说明 |
| --- | --- | --- |
| core / config / network / storage / download | ✅ 可用 | 下载引擎含集成测试（本地假 HTTP 服务器） |
| update | ✅ 可用 | 检查更新 + APK 下载接入引擎 |
| game | ✅ 可用 | 版本清单→安装任务→实例→启动命令（桌面可真启动） |
| mods | ✅ 可用 | Modrinth 完整 / CurseForge 需 Key / mrpack / 本地模组 |
| auth | ✅ 可用 | 离线/微软设备码/authlib 账号仓已接上游账号页（M5，待真机验收） |
| ai | ✅ 可用 | OpenAI 兼容 + SSE + 工具注册表 + Agent 循环 |
| ui | ✅ 可用（降级为开发面） | Slint 15 页面保留，Android 入口已切换为上游 ZyNova UI（v0.2.0） |
| platform | ✅ 可用 | 桌面实现 + Android JNI（路径/SAF/通知/Toast） |
| app | ✅ 可用 | 全部回调已接线（安装/启动/资源/账号/AI/文件/更新/设置） |
| android | ✅ 可用 | 上游 ZyNova UI 作为应用入口 + Rust 底层 JNI 全套（配置/下载/版本实例/账号/资源，M2-M5）；CI 产出 APK，v0.2.8 已发布 |
| 启动链桥接（能玩的关键） | ✅ 已接入 | Kotlin 桥 `ZynovaBridge.launchGame` + JNI；首次启动需「所有文件访问」权限，自动解包 components + JRE + JNA；v0.2.8 已发布，待真机验收 |

## 3. 开发循环（重要：云端编译）

编译与测试主要在 GitHub Actions 云端完成；开发设备为 Android 手机 proot，但**本地其实有
Rust 工具链**（`export PATH="$HOME/.cargo/bin:$PATH"` 后 `cargo test --workspace` 可跑，
需先 `apt install pkg-config libfontconfig1-dev`），本地 clippy 已装，可本地预检。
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
- 提交身份固定为 `MuseAi-Meta[bot]`（仓库所有者 2026-12-21 要求，
  git config 已设 `247653357+MuseAiBot@users.noreply.github.com`）。
- CI 日志带 ANSI 色码，抓错误先 `sed 's/\x1b\[[0-9;]*m//g'` 再 grep。

## 4. 关键决策记录（ADR 摘要）

1. **启动链 = 复用 ZL2 引擎 + 最小 JNI 桥**（v2 再逐步替换为纯 Rust）。
   代价：整包必须 GPL-3.0 + 第7条 a-f 附加条款。上游源码以 vendored 形式放在 `upstream/zynova/`
   （GPL-3.0，原样导入，不修改上游代码；CI 构建时打补丁；整包分发遵循 GPL-3.0 + 第7条 a-f 附加条款）。
2. **凭据不进普通配置**：`SecretsStore`（0600 文件，Debug 脱敏，日志禁令全仓执行）。
3. **每模块一个 crate**，业务零 JNI；平台交互全部收敛在 zynova-platform。
4. **命名定版**：包名 `com.zzy89216.zynovarust`、应用名 `ZyNova Rust`、
   公共目录 `/sdcard/ZyNovaRust`（常量在 `zynova-core/src/links.rs`，与上游 UI 一致）。
5. **微软登录已接**（M5，设备码流程经 Rust 账号仓暴露给上游账号页，待真机验收）。
6. **失败 = 明确提示**：所有 UI 回调已接真实能力，失败通过 Toast 报告原因（不再有
   "未接线"占位）；文档状态表如实标注未完成项。
7. **游戏目录独立**：公共游戏目录 `/storage/emulated/0/ZyNovaRust`，不与上游共用；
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

## 6. 下一步工作

M2-M5 已全部完成并关闭议题 #1-#4，v0.2.8 已发布；此后 vendored 已同步上游 28.9.5（2027-01-01）、引擎接缝小块迁至第三十二块，但尚未发新版、未真机验证，远未脱离原版。下一步：

1. **v0.2.8 真机验收**（清单见 TEST_REPORT.md）：覆盖安装后不走初始条款与年龄验证、启动直达主页；关于页许可证全文可打开；UI 为上游默认视觉、启动直达主页无迁移页；设置改后杀进程恢复；
   Rust 下载装版本；装 1.20.1 建实例进世界；账号/资源页全流程；
   logcat `RustCore: init = true` 且无 JNI 错误。
2. 验收发现的问题逐个修复发版。
3. 后续：加载器安装（Fabric/Quilt/Forge/NeoForge）、AI 工具集、
   正式签名（当前为上游 debug keystore）。

## 7. 环境备忘（本机）

- Rust 工具链：`$HOME/.cargo/bin`（stable + rustc + cargo + rustfmt + clippy；可本地跑测试与静态检查）。
- 本地跑测试需要：`apt install pkg-config libfontconfig1-dev`（Slint 依赖）。
- crates.io 被墙：如需本地 metadata，配置 rsproxy（`~/.cargo/config.toml`，本机未配，不影响云端）。
- 凭据不落仓库、不进文档；推送凭据由仓库所有者按需提供。
- 手机产出物目录：`/sdcard/Download/DSH-Go/`。
