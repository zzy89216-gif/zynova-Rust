# zynova-Rust 架构说明

## Android 打包与启动链

```
┌──────────────── APK（Gradle :ZalithLauncher:assembleRelease）────────────────┐
│  上游 Compose UI (Splash/MainActivity) ← 应用入口（v0.2.0 架构反转）          │
│  RustCore/RustConfig/RustDownload/RustGame/RustAccount/RustResource (Kotlin) │
│  zynova-android (Rust cdylib)：JNI 底层服务（M2-M5）+ Slint 开发面           │
│  上游 ZyNova/ZalithLauncher2 (vendored 源码)：启动引擎 / VMActivity / JRE    │
└─────────────────────────────────────────────────────────────────────────────┘
```

- 构建脚本 `scripts/patch_upstream.py` 在 CI 工作区给 vendored 的上游源码（`upstream/zynova/`，GPL-3.0，原样导入；整包分发遵循 GPL-3.0 + 第7条 a-f 附加条款）打补丁，不修改上游代码：
  包名改为 `com.zzy89216.zynovarust`；保留上游 `SplashActivity` 为应用入口，
  Rust/Slint 的 `NativeActivity` 降级为开发面（仅注册）；拷贝 `android/bridge/` 全部
  Kotlin 桥与 `libzynova_android.so`；注入 `RustCore.init` 并把设置单元/下载/清单等
  调用点接到 Rust；只保留 arm64 ABI。
- 路径：Rust 侧游戏根目录在 Android 上为公共目录 `/storage/emulated/0/ZyNovaRust`（与上游 UI 的 `PUBLIC_GAME_DIR_NAME` 一致）
  （无「所有文件访问」权限时回退私有 `base/games`）；`ZynovaBridge.launchGame` 把上游
  `GamePathManager` 切到同一目录，因此 `versions/libraries/assets` 两边共用同一套文件。
- 启动：Rust `do_launch`（Android）→ `Platform::launch_game`（JNI）→
  `ZynovaBridge.launchGame`：解包 components/JRE/JNA（与上游启动页相同的任务）→ 刷新版本 →
  离线账号 → `runGame` 启动 `VMActivity`。
- Rust 动态库用 NDK r30（clang 21）编译：skia 预编译库正是该工具链产物，
  r30 的 `libc++_shared.so` 包含其所需的全部 `__ndk1` 符号
  （v0.1.1 启动崩溃的根因即 r25c 的 libc++ 缺这些符号）。

## 下载与刷新（性能设计）

- 下载事件在 `zynova-app` 合并：最多每 300ms 刷一次 UI（空闲 0 次），下载行模型原地更新，
  最多渲染 150 行（运行中优先），其余只计数。
- 版本清单用 `Arc` 缓存 + 磁盘缓存（启动即显示再后台刷新），已安装集合同样缓存；
  搜索输入防抖 120ms。详见 [PERFORMANCE.md](PERFORMANCE.md)。
- 设置改动走 channel 后台合并（350ms）再写盘；AI 流式输出最多每 80ms 刷一次 UI。

## 分层

```
        zynova-app (桌面/Android 入口)
              │
        zynova-ui (Slint 界面)
              │
        zynova-core (核心: 错误/事件/路径)
       ┌──────┼────────────┐
 zynova-config zynova-storage zynova-network
       └──────┴────┬────────┘
        zynova-download (下载引擎)
              │
   zynova-game / zynova-mods / zynova-auth / zynova-ai
              │
        zynova-platform (Android 桥接, 唯一 FFI 边界)
```

规则：

1. 业务逻辑不碰 JNI；所有 Android 系统交互收敛在 `zynova-platform`。
2. 上层只依赖下层，禁止反向依赖。
3. UI 与后台任务隔离：后台通过事件总线推送进度，UI 只读状态。

## 下载引擎（zynova-download）

- 统一任务接口：Minecraft 原版资产 / Modrinth / CurseForge 全部走 `TaskSpec`。
- 多源容错：每个任务可声明多个候选 URL，结合主机健康度动态排序。
- 分段下载：大文件按范围（HTTP Range）拆成多段并行，小文件单流。
- 断点续传：进度写入 `.part` 旁的 `.part.meta.json`，重启后恢复；服务器不支持
  Range 时自动退化为单流并重新下载。
- 校验：完成后按 SHA-1 流式校验，不通过视为失败（不伪造成功）。
- 重试：指数退避 + 抖动，可配置次数；失败保留临时文件以便手动重试。
- 取消与暂停：暂停保留进度，取消清理临时文件。
- 持久化：任务状态写入 SQLite，重启后自动恢复未完成任务。
- 流式写盘：所有下载分块写入，不把大文件读进内存。

## 安全

- 路径穿越防护：所有落盘路径必须位于对应数据目录之内（`zynova-core::safe_path`）。
- 凭据独立存储（0600 权限），不写入普通配置，不进日志，Debug 输出自动脱敏。
- 远程数据（版本 JSON、API 响应）一律视为不可信输入，用强类型反序列化解析。

## 诚实状态（v0.2.8）

已完成：**M2-M5 底层全部 Rust 化**（议题 #1-#4 已关闭，CI 与 Android 构建全绿）——
M2 配置存储（KvStore + 六类设置单元，MMKV 回退播种/双写兜底）；
M3 下载引擎（JNI 队列/快照/控制，失败回退上游 Kotlin 引擎）；
M4 版本清单拉取缓存/原版安装/实例 CRUD；
M5 账号（离线/微软设备码/authlib）与资源搜索（Modrinth/CurseForge）。
另有：上游 Compose UI 直用（v0.2.0 架构反转，Slint 降级开发面）；AI 对话；更新检查；
Android 整包构建并发布（NDK 全线 r30，核心库符号级复核通过）。
vendored 已于 2027-01-01 同步上游 ZyNova 28.9.5，启动引擎与加载器安装接缝小块迁 Rust 至第三十二块（桥优先、回退 vendored）；仍为 v0.2.8、未发新版、未真机验证。通道自有化：公告、插件工坊、更新检查（latest 与列表）全部指向本仓库
（GitHub Pages / jsDelivr / raw / API 多镜像），不拉上游原版源；补丁脚本
对残留上游地址报错守门。仍依赖 vendored 的：Compose UI、启动引擎、
渲染器与 JRE 随包组件。

Discord 游戏状态（实验性）已配未发版：SDK 由 CI 注入、同步上游 28.9.9 修复，未真机验证，v0.2.8 下载不含。
未完成：加载器安装执行（Fabric/Quilt/Forge/NeoForge，接缝小块已迁至第三十二块）；AI 工具集；正式签名 keystore；
Android 端 GPU 渲染路径（当前软件渲染，开发面）。
真机验收：v0.2.0 上游 UI 可进（已实测）；v0.2.8 许可证 GPL-3.0 第7条 a-f（关于页可查，不走初始条款与年龄验证），UI 为上游默认视觉，M2-M5 端到端验收待进行
（清单见 [TEST_REPORT.md](TEST_REPORT.md)）。
本文件随开发进度更新；未实现的能力一律标注"未实现"，不用占位代码冒充完成。
