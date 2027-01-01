# 测试报告（v0.2.8 已发布版 + 未发布变更待验）

> 未发布变更（vendored 同步上游 28.9.5、接缝迁 Rust 至第三十二块、Discord 状态已配同步上游 28.9.9 修复）尚未发新版、未真机验证；下方测试数与基准为 v0.2.8 时点快照，接缝新增回归测试未在此重数，以 CI 当次结果为准。

## 环境与方法

- 主 CI：GitHub Actions `ci.yml`（ubuntu-latest，Linux x86_64）
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
  - `cargo check --workspace`
  - 性能基准：`cargo test -p zynova-app --lib perf -- --nocapture`
  - Android arm64 编译检查：`cargo check --workspace --target aarch64-linux-android`
- Android 打包：`android-build.yml` / `release.yml`
- Rust 动态库用 NDK r30（clang 21）交叉编译（与 skia 预编译库同一工具链）
  - 上游 ZyNova 引擎源码 vendored 在 `upstream/zynova/`，CI 内打补丁（包名 / 上游入口保留 / Kotlin 桥 / .so）
  - Gradle `:ZalithLauncher:assembleRelease` 产出 APK 并发布到 GitHub Release
- 本地验证：开发机（aarch64 Linux）`cargo test --workspace` 与 CI 同样全绿；本地 clippy 已装。

## 单元/集成测试结果

| crate | 测试数 | 说明 |
| --- | --- | --- |
| zynova-ai | 16 | SSE 解析、Agent 循环、工具注册、会话 |
| zynova-app | 6 | 错误展示等；性能基准另计 |
| zynova-auth | 32 | 离线 UUID、微软设备码流程、authlib、令牌脱敏 |
| zynova-config | 15 | v1→v2 迁移、损坏自愈、备份、原子写、KvStore 键值存储 |
| zynova-core | 16 | 错误/事件/路径/安全路径/工具函数 |
| zynova-download | 6 + 7 | 引擎单测 + 本地假 HTTP 服务器集成测试（分段/续传/暂停恢复/取消/优先级/校验失败/恢复） |
| zynova-game | 55 | 清单/版本 JSON 宽容解析/规则/库与 natives/资产/实例/Java 发现/启动命令 golden |
| zynova-mods | 45 | Modrinth/CurseForge 解析、mrpack、本地模组、资源包、依赖解析、缓存 |
| zynova-network | 9 | 限速、重试抖动的边界、镜像排序、健康度 |
| zynova-platform | 2 | 平台单例切换（串行化，避免测试竞争） |
| zynova-storage | 6 | 迁移、下载历史、实例、账号、会话、缓存 TTL |
| zynova-ui | 0 | 仅 Slint 编译，无逻辑单测 |
| zynova-update | 5 | 版本比较、节流缓存 |
| **合计** | **约 220** | 全部通过 |

Android arm64 `cargo check`：通过（含 zynova-platform 的 JNI 实现）。

## 性能基准（CI 实测，ubuntu-latest）

```
PERF installed_check x700: fs_stat=1.780157ms cached_set=330.571µs
PERF filter_versions x700 -> 111 rows: 518.787µs
PERF build_task_rows x1000: 3.209049ms (per refresh)
```

详见 [PERFORMANCE.md](PERFORMANCE.md)。

## 真机验证（进行中）

- 未发布变更：**待真机验收**——Discord 发呆/Playing 两档、退出游戏回发呆、关应用清除；接缝桥优先与 Rust 不可用时回退 vendored。

- `v0.2.8`：已发布（2026-12-22）：许可证升级 历史排除许可
  （GPL-3.0 第7条 a-f），关于页合规板块与应用内全文页同步；移除初始条款三页
  与年龄验证，启动直达主页。CI 与 Android 构建全绿。**待真机验收**：
  覆盖安装 v0.2.7 后不弹条款/年龄页、直达主页、关于页全文打开。
- `v0.2.6`：已发布（2026-12-21）：UI 回滚版，撤销 v0.2.3–v0.2.5 液态玻璃
  视觉改造（玻璃参数/默认背景色团/胶囊弹动/侧边栏抽屉/字体锁定），
  恢复上游默认 UI；保留品牌对齐、更新检查、迁移页移除、正版登录共用原版。
  CI 与 Android 构建全绿。**待真机验收**：首页/顶栏/设置侧边栏为上游默认视觉，
  启动直达主页。注意：已手动改过模糊/玻璃强度等设置的老用户，存档值仍生效，
  如需完全默认可在设置中重置或清数据。
- `v0.2.2`：已发布（2026-12-21）：M2-M5 底层全部 Rust 化（配置/下载引擎/
  版本清单与安装/实例/账号/资源搜索），议题 #1-#4 已关闭，CI 与 Android 构建全绿。
  **待真机验收**，清单：
  1. 改一个设置 → 杀进程重开 → 值由 Rust 存储恢复；logcat `RustCore: init = true`、无 JNI 错误；
  2. 实际安装一个版本，确认 Rust 下载进度/完整性，异常时自动回退不中断；
  3. 版本页安装 1.20.1 → 实例创建 → 启动进世界；清单离线缓存表现；
  4. 账号页离线/微软/外置登录全流程；资源页搜索并安装进实例目录（CurseForge 需 API Key）。
- `v0.2.1`：已发布（2026-12-21）：上游 UI 本地化三连修——跳过首启引导（地区门 +
  年龄/条款）、公有游戏目录独立为 `ZyNovaRust`、品牌指向本项目。**待真机验证**。
- `v0.2.0`：已发布（2026-12-21）：**架构反转**——打开即上游 ZyNova 原版 UI
  （真机实测：能进 ✓），Rust 底层经 `RustCore` JNI 挂载（logcat `RustCore: init` 待复核）。

- `v0.1.3`：已发布（2026-12-20）：修复 v0.1.2 首开即退（JNI `getExternalFilesDir`
  漏传参数导致目录解析失败，且失败被静默吞掉）；外部目录失败时回退内部
  `getFilesDir()`。版本 Code 4，可覆盖安装 v0.1.2。**待真机安装验证**（步骤同 v0.1.1）。
- `v0.1.2`：已发布（2026-12-20）：修复 v0.1.1 的 dlopen 加载崩溃（全线切换 NDK r30，
  匹配 skia 预编译库工具链；CI 全绿 + APK 交叉校验通过 + readelf 复核 5 个致命符号消失）。
  真机实测：**核心库加载成功、Rust 代码首次真正启动**，但首开即退——目录解析 bug，
  已由 v0.1.3 修复。
- `v0.1.1`：已发布（2026-12-19）。真机实测**启动即崩溃**：skia 预编译库（clang 21）
  引用的 `__ndk1` 符号在 r25c 的 libc++_shared 中不存在；请勿使用，已被 v0.1.2 取代。
- `v0.1.0`：已发布（2026-12-19），APK 启动即崩溃（`libc++_shared` 符号缺失，已定位到
  NDK 版本不一致）；请勿使用。
- 验收步骤（适用于当前版本）：安装 APK 后：
  1. 打开应用 → 按提示授予「所有文件访问」权限；
  2. 账号管理 → 离线登录；
  3. 版本管理 → 安装 1.20.1（会入队版本 JSON / 客户端 / 库 / 资产）；
  4. 实例页 → 启动（首次会解包内置 JRE，需等待）。
- 验收目标：进入世界。

## 已知问题 / 未完善

- 加载器安装（Fabric/Quilt/Forge/NeoForge）未实现；目前仅原版。Modrinth 模组可下载但原版实例无法加载。
- 我们 UI 的实例目录（`games/instances/<名称>`）与上游启动引擎使用的版本目录（`<游戏目录>/versions/<版本>`）尚未对齐；存档/模组目录以上游为准。
- AI 工具集未接（仅对话）。
- 微软登录已接 Rust 账号仓（M5），待真机验收。
- Android 首次启动需手动授予「所有文件访问」，未做引导页。
- 正式签名 keystore 尚未配置（当前 Release 使用上游 debug keystore，密文入库、口令存 Actions Secret）。
