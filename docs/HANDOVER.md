# 交接文档（Handover）

> ## ⛔ 先读红线：绝对不得改动上游原仓库（zzy89216-gif/zynova / ZyNova）。
> 上游只读；同步 = 拷贝进本仓库 vendored 目录；一切推送只到 zynova-Rust。
> 详见根目录 [AGENTS.md](../AGENTS.md)。

> 给"下一个接手的人"（可能是未来的你、新的协作者或新的 AI）：读完这一页就能继续开发。
> 配套阅读：[README](../README.md) · [架构说明](ARCHITECTURE.md) · [致谢](CREDITS.md) · [性能](PERFORMANCE.md) · [测试报告](TEST_REPORT.md) · [更新日志](../CHANGELOG.md)

## 1. 项目一句话

ZyNova Launcher 的 Rust 重构版。**v0.2.0 架构反转**：Android 端直接用上游 ZyNova 的
Compose UI（vendored，GPL-3.0；整包分发遵循 GPL-3.0 + 第7条 a-f 附加条款），底层业务逻辑**已全部 Rust 化并经 JNI 暴露**
（M2-M5 完成，议题 #1-#4 已关闭；当前版本仍为 v0.2.8，vendored 已于 2027-01-01 同步上游 ZyNova 28.9.5、尚未发新版，启动引擎与加载器安装接缝小块迁 Rust 至第三十二块（桥优先、回退 vendored），Compose UI、启动引擎主体、渲染器与 JRE 仍为 vendored 原版、远未脱离原版；许可证 GPL-3.0 第7条 a-f 并移除初始条款与年龄验证，启动直达主页，许可证见关于页；UI 为上游默认视觉，待真机验收；Discord 游戏状态实验性已配未发版——SDK 由 CI 注入私有资产、已同步上游 28.9.9 修复、未真机验证，v0.2.8 下载不含，细节见第 8 节）。
Slint UI 保留为桌面开发循环。目标平台 Android arm64。

## 2. 当前状态（模块表为 M2–M5 完成时口径，未发布变更见第 1、6、8 节）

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

M2-M5 已全部完成并关闭议题 #1-#4，v0.2.8 已发布；此后 vendored 已同步上游 28.9.5（2027-01-01，上游最新正式版已到 28.9.9、vendored 本体未整包跟进，仅 Discord 修复单独同步）、引擎接缝小块迁至第三十二块，Discord 状态已配未发版，但尚未发新版、未真机验证，远未脱离原版。下一步：

1. **v0.2.8 真机验收**（清单见 TEST_REPORT.md）：覆盖安装后不走初始条款与年龄验证、启动直达主页；关于页许可证全文可打开；UI 为上游默认视觉、启动直达主页无迁移页；设置改后杀进程恢复；
   Rust 下载装版本；装 1.20.1 建实例进世界；账号/资源页全流程；
   logcat `RustCore: init = true` 且无 JNI 错误。
2. 未发布变更真机验收：Discord 发呆/Playing 两档与退出回发呆（第 8 节）、接缝第三十二块桥优先与回退；验收发现的问题逐个修复发版。
3. 后续：加载器安装（Fabric/Quilt/Forge/NeoForge）、AI 工具集、
   正式签名（当前为上游 debug keystore）。

## 7. 环境备忘（本机）

- Rust 工具链：`$HOME/.cargo/bin`（stable + rustc + cargo + rustfmt + clippy；可本地跑测试与静态检查）。
- 本地跑测试需要：`apt install pkg-config libfontconfig1-dev`（Slint 依赖）。
- crates.io 被墙：如需本地 metadata，配置 rsproxy（`~/.cargo/config.toml`，本机未配，不影响云端）。
- 凭据不落仓库、不进文档；推送凭据由仓库所有者按需提供。
- 手机产出物目录：`/sdcard/Download/DSH-Go/`。

## 8. Discord Social SDK 私有仓注入（实验性游戏状态，2027-01-01 落地）

- **初始化铁律（28.9.6 真机崩溃根因）**：创建 Client 前必须反射调 `DiscordSocialSdkInit.setEngineActivity(activity)` 且主线程执行，否则 SDK 内部 Context 为空、connect 异步 NPE 拖崩启动器（try/catch 兜不住异步异常）。状态两档：主界面/其他界面「正在 ZyNova Launcher 发呆」，游戏 Playing + 版本时长，退出回发呆、关应用清除。Rust 同步原版修复，仍 v0.2.8 不发版。
- **状态类型铁律（28.9.7 真机发呆不显示根因）**：两档都必须用 `ActivityTypes::Playing`（0）。SDK 头文件明说只有 Playing 真正相关、其余枚举只是完整性；`CustomStatus`（4）是用户自己的自定义状态，应用经 RPC 发 type=4 客户端不渲染。发呆文案放 details + `StatusDisplayType=Details`。⚠️ 跨进程铁律（上游 28.9.8 真机退出游戏回发呆不显示根因）：游戏在 :game 独立进程，单例/inGame 每进程各一份；状态只归主进程管，主进程 onResume 无条件补挂发呆，游戏进程退出 `backToIdle()` 必须什么都不做、绝不能 `stop()` 清状态。大图直接传官网图标 https URL，不依赖后台 logo 资产。按钮自己资料页看不到是 Discord 规则、别人能看到，代码不改。已同步上游 28.9.9 正式版修复，Rust 仍 v0.2.8 不发版。

> ⚠️ 这一套很容易出问题，改之前先读完本节。核心红线：**SDK 本体禁止进任何公开仓库**（Discord Social SDK Terms 禁止再分发 SDK 二进制；只能随应用成品分发）。源码里只有集成代码（原生桥、Kotlin 开关、CI 注入脚本），没有 SDK 文件。

- **SDK 放哪**：私有仓库 `zzy89216-gif/zynova-private-assets`（private，别人看不到）根目录的 `discord-sdk.zip`，zip 里只放一个文件 `discord_partner_sdk.aar`（release 版）。当前版本 Social SDK 1.11.25943（2026-12-17 发布），aar 约 29MB。
- **构建怎么拿到**：CI 的 `Fetch Discord Social SDK (optional)` 步骤用只读 deploy key 拉私有仓。两仓（ZyNova、zynova-Rust）Actions secret 名：`PRIVATE_ASSETS_DEPLOY_KEY`（只读部署私钥，公钥在私有仓 Deploy keys）、`DISCORD_SDK_SHA256`（zip 的 SHA256 校验值，构建时 `sha256sum -c` 钉死，值只存 secret、不写进文件/日志）；`DISCORD_SDK_URL` 是旧的无认证地址兜底，现行不用、保持为空。secret 值绝不写进仓库、文档或聊天。
- **注入后放哪**：CI 解压 zip，把 `discord_partner_sdk.aar` 复制到 `modules/ZalithLauncher/libs/`（Rust 仓是 vendored 的 `upstream/zynova/modules/ZalithLauncher/libs/`，由 `scripts/patch_upstream.py` 注入桥代码，**不要直接改 vendored 目录、不要推回原版**）。`build.gradle.kts` 检测到该 aar 才置 `DISCORD_SDK_AVAILABLE=true` 并编译原生桥 `discord_bridge.cpp`（Android.mk 里 `import-module,prefab/discord_partner_sdk`）。
- **头文件路径（2027-01-01 真踩过）**：aar 的 prefab 头文件在 `prefab/modules/discord_partner_sdk/include/discordpp.h`，include 目录直接导出，所以桥代码写 `#include <discordpp.h>`，**不是** `<discord_partner_sdk/discordpp.h>`——写错会在原生编译报 `fatal error: 'discord_partner_sdk/discordpp.h' file not found`，两仓同因。`DISCORDPP_IMPLEMENTATION` 必须在 include 前定义且全工程只定义一次。
- **异常开关（2027-01-01 真踩过）**：ndk-build 默认 `-fno-exceptions`，桥代码用了 try/catch，Android.mk 的 `zynova_discord` 模块必须带 `LOCAL_CPPFLAGS += -std=c++17 -fexceptions`（Rust 仓在 `scripts/patch_upstream.py` 注入的 Android.mk 段里），少了报 `cannot use 'try' with exceptions disabled`。
- **没 SDK 时**：私有仓没有 zip、secret 没配、或本地构建，都自动跳过注入，`DISCORD_SDK_AVAILABLE=false`，游戏状态功能自动关闭，构建照常出包。不要为了本地能编就把 aar 提交进仓库。
- **全架构直接带（维护者 2027-01-01 定）**：SDK 全部 ABI（arm64-v8a / armeabi-v7a / x86 / x86_64）直接怼进包，不要为了省体积裁任何架构；分架构包带对应架构、通用包带全部（splits 配置含四架构 + universal，无 abiFilters 过滤；2027-01-01 真构建原生桥四架构均编译通过）。包体积实测：全部 APK 产物合计比无 SDK 时大约 31MB，Rust arm64 包大约 4MB。
- **包体积影响**：aar 含 4 个 ABI 的 `libdiscord_partner_sdk.so`（arm64 约 8.4MB、v7a 约 5.4MB、x86 约 9.5MB、x86_64 约 9.0MB，未压缩），通用包预计增大约 30MB 量级、分架构包每包约 5–9MB 量级（APK 内压缩后更小，实测以构建产物为准）。发版前评估通用包体积，必要时考虑只给分架构包带 SDK。
- **SDK 更新换新版步骤**：① 维护者登录 Discord 开发者后台 → ZyNova Launcher 应用 → 左侧「游戏」→ Social SDK「下载」，下最新版 C++ 大包（约 750MB，没有单独安卓包；首次需先填「快速开始」表单才解锁下载）；② 解压后取 `discord_social_sdk/lib/release/discord_partner_sdk.aar`（约 29MB），**千万别拿 `lib/debug/` 里的同名文件（约 280MB，调试版不能用）**；③ 把 aar 单独打成 `discord-sdk.zip`（zip 根目录就是 aar 本身），覆盖私有仓根目录同名文件；④ 算新 zip 的 SHA256，更新两仓 `DISCORD_SDK_SHA256` secret（GitHub 仓库 Settings → Secrets and variables → Actions，或用 API 加密写入）；⑤ 手动触发两仓构建验证：日志出现 `Discord SDK injected` 且校验 `OK`、原生桥编译过、产物包体积符合预期；⑥ 真机装 Discord 并登录，启动游戏看状态显示、退出清除。换版只动私有仓和 secret，不动公开仓代码（除非 SDK API 变了要改桥）。
- **常见故障排查**：
  - 日志 `Discord SDK not supplied`：私有仓没有 zip，或 `PRIVATE_ASSETS_DEPLOY_KEY` 没配/被删，或 deploy key 被私有仓移除。查 secret 是否存在、私有仓根目录文件名是否为 `discord-sdk.zip`。
  - `sha256sum` 校验失败：zip 换过但 secret 没同步更新，或上传的 zip 与算校验的不是同一个文件。重算 SHA256 并更新两仓 secret。
  - `discordpp.h file not found`：头文件路径写错，见上（`<discordpp.h>`）。
  - 原生桥 API 编译错误：SDK 大版本升级改了 API，对照新版 aar 里 `discordpp.h` 的签名改桥代码，两仓桥（原版 `modules/ZalithLauncher/src/main/jni/discord_bridge.cpp`、Rust `android/discord/discord_bridge.cpp`）要同步改。
  - 状态不显示但构建正常：先确认包是带 SDK 的官方构建（`DISCORD_SDK_AVAILABLE=true`），手机装了 Discord 并已登录，设置里「Discord 游戏状态（实验性）」开关开着；大图传官网图标 URL，不依赖后台资产；退出游戏回发呆靠主进程 onResume 补挂，游戏进程不清状态。
  - 时间戳单位：官方文档秒/毫秒说法冲突，桥代码暂按毫秒传，真机计时不对改秒。
- **账号与密钥**：Application ID 是公开编号，写在 `DiscordPresence.kt`；Client Secret / Bot Token / Public Key 本功能都用不到，绝不写进仓库或聊天。免认证 Rich Presence 不拿用户令牌、不绑账号。
- **状态**：注入管道与校验已于 2027-01-01 真构建验证（日志 `Discord SDK injected`、校验 OK）；真机状态显示未验，发版前必须真机验。

- Rust 仓特别注意：桥源文件在 `android/discord/discord_bridge.cpp`，构建时由 `scripts/patch_upstream.py` 注入 vendored；改桥只改 `android/discord/`，绝不直接改 `upstream/zynova/`、绝不推回原版。仍 v0.2.8 未发新版，SDK 注入只进 main 构建验证。
