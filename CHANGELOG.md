# 更新日志（Changelog）

- Discord 状态同步上游 28.9.9 修复（未发版，仍 v0.2.8）：退出游戏回发呆跨进程修复（状态只归主进程管、游戏进程退出不清状态）、图标改官网图标 URL、按钮代码不改。未真机验证。

- 加载器安装接缝第二十八至三十二块：Cleanroom 安装器链接、OptiFine 官网/BMCLAPI 名称解析、OptiFine adloadx 下载链接提取、Forge HTML 版本元信息迁 Rust，桥优先回退 vendored；版本列表网络拉取/安装执行仍 vendored，未真机。
- 加载器安装接缝第二十八至三十二块：Cleanroom 安装器下载链接、OptiFine 官网列表名称解析（display/file/version/inherit/日期/Forge 列/preview）、OptiFine BMCLAPI 名称解析、OptiFine adloadx 下载链接提取、Forge 官网 HTML 版本元信息（name/branch/time/推荐标签）迁到 Rust 自有实现（带回归测试），经 JNI 桥优先调用，Rust 不可用或无命中时回退原 vendored 逻辑。加载器版本列表网络拉取、日期解析、profile 落盘、安装器执行与真机安装仍为 vendored 原逻辑，未真机验证。
- 加载器安装接缝第二十三至二十七块：Forge 分支解析、首选文件选择、NeoForge 无效版本判定、OptiFine 真实版本名、Forge HTML MD5 提取迁 Rust，桥优先回退 vendored；版本列表网络拉取/安装执行仍 vendored，未真机。
- 加载器安装接缝第十九至二十二块：ForgeBuildVersion 解析、NeoForge 版本解析/baseUrl、Fabric/Quilt profile 与 Forge 安装器下载 URL 拼装、Forge 安装 token 替换迁 Rust，桥优先回退 vendored；下载/解压/安装执行仍 vendored，未真机。
- 启动引擎接缝第十六至十八块：extractUntilCharacter、containsChinese、LevCalculator.calc 迁 Rust，桥优先回退 vendored，未真机。
- 启动引擎接缝第十三至十五块：tokenize、decodeUnicode、stripColorCodes 迁 Rust，桥优先回退 vendored，未真机。
本文件记录 zynova-Rust 的每个阶段进展与版本变更。
格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)。


## [未发布] — 2027-01-01 — 同步上游 28.9.5，JRE 主版本解析与启动参数拆分、module path、Base64 判定与 options 解析迁 Rust
- Discord 游戏状态（实验性）：与原版同套官方 Social SDK 免认证 Rich Presence，显示 Playing ZyNova Launcher + Minecraft 版本 + 时长，按钮跳官网与 GitHub，服务器地址默认不显示；SDK 不进仓库、CI 注入，未注入功能自动关闭。未发新版、未真机验证。

- vendored 同步上游 ZyNova 28.9.5（正式版，只读拷贝构建所需文件，只留 arm64-v8a，keystore 密文不覆盖，公告通道仍指本仓库）。
- 加载器安装接缝第二十三至二十七块：Forge 版本分支解析（特殊版本/1.7.10 分支）、BMCLAPI 首选文件选择（installer>universal>client）、NeoForge 无效版本判定（47.1.82/-alpha）、OptiFine 真实版本名、Forge 官网 HTML MD5 提取迁到 Rust 自有实现（带回归测试），经 JNI 桥优先调用，Rust 不可用或 vendored 会抛错/无命中时回退原 vendored 逻辑。加载器版本列表网络拉取、profile 落盘、安装器执行与真机安装仍为 vendored 原逻辑，未真机验证。
- 加载器安装接缝第十九至二十二块：ForgeBuildVersion 四段解析、NeoForge 原始版本解析（构建版本/展示名/对应 MC 版本/Maven baseUrl，含 1.20.1 旧版 19 开头、0 开头特殊版、26.1+ 新格式）、Fabric/Quilt/LegacyFabric profile JSON 地址与 Forge 安装器下载地址拼装、Forge 安装处理器 token 替换（非法模式回退 vendored 抛同样的错）迁到 Rust 自有实现（带回归测试），经 JNI 桥优先调用，Rust 不可用时回退原 vendored 逻辑。加载器下载、解压、安装处理器执行与真机安装仍为 vendored 原逻辑，未真机验证。
- 启动引擎接缝第十六至十八块：extractUntilCharacter（JRE release 解析）、containsChinese（平台搜索中文判定，含 vendored 字符类字面 `|` 行为）、LevCalculator.calc 编辑距离（UTF-16 代码单元语义）迁到 Rust 自有实现（带回归测试），经 JNI 桥供 StringUtils 优先调用，Rust 不可用或解析不出时回退原 vendored 逻辑。未真机验证。
- 启动引擎接缝第十至十二块：module-info.class 模块名解析、启动参数 `${}` 占位符替换（键值对保序传桥）、带引号参数拆分（Kotlin 空白字符集钉住）迁到 Rust 自有实现（带回归测试），经 JNI 桥供 LaunchArgs/StringUtils 优先调用，Rust 不可用或解析不出时回退原 vendored 逻辑。未真机验证。
- 启动引擎接缝第七至九块：module path 条目解析、Base64 intrinsic 判定、options.txt 解析迁到 Rust 自有实现（带回归测试），经 JNI 桥供 LaunchArgs/MCOptions 优先调用，Rust 不可用时回退原 vendored 逻辑。未真机验证。
- 启动引擎接缝第六块：启动参数拆分迁到 Rust 自有实现（带回归测试，语义与原 vendored Kotlin 一致），经 JNI 桥 `game.splitLaunchArgs` 供 LaunchArgs 优先调用，Rust 不可用时回退原 vendored 逻辑。未真机验证。
- 启动引擎接缝第五块：JRE 主版本解析迁到 Rust 自有实现（带回归测试，语义与原 vendored Kotlin 一致），经 JNI 桥 `game.javaMajorVersion` 供 RuntimesManager 优先调用，Rust 不可用时回退原 vendored 逻辑。Compose UI、启动引擎主体、渲染器与 JRE 仍为 vendored 原版，未真机验证。

## [未发布] — 2026-12-30 — 同步上游 28.9.0，许可证改 GPL-3.0 第7条 a-f

- vendored 同步上游 ZyNova f9fe31a（28.9.0），补丁脚本适配三棵树源码分离，onboardingIsMinor 默认改 false 防中国区误拦，公告/插件工坊改指本仓库。
- 删除历史排除条款，许可证改为 GPL-3.0 + 第7条 a-f 附加条款，网站与应用内文案同步。
- 官方口径修正：软件内与网站统一为 ZyNova 官方 Rust 版（维护者 zzy），相对 ZalithLauncher2 为非官方衍生。
- 通道自有化补全：公告与插件工坊的全部镜像源（镜像站/GitHub Pages/jsDelivr/raw/API 兜底）整链改指本仓库，此前只改了 raw 一条、应用仍会优先拉原版公告与插件索引；更新检查的 Release 列表接口（含 prerelease）一并改指本仓库；盗版警告页显示地址改指本仓库。补丁脚本加守门，通道文件或 UrlManager 残留上游地址直接报错。网站新增 announcement.json 与 plugins/index.json 副本供 GitHub Pages 通道，改公告/索引须与根目录文件同步。
- 启动引擎接缝第一块：LWJGL 版本探测迁到 Rust 自有实现（zynova-game launch 模块，带回归测试，语义与原 vendored Kotlin 一致），经 JNI 桥 `game.lwjglVersion` 供 LaunchArgs 优先调用，Rust 不可用时回退原 vendored 逻辑。Compose UI、启动引擎主体、渲染器与 JRE 仍为 vendored 原版。
- 启动/下载接缝第二块：库坐标转本地路径规则迁到 Rust 自有实现（带回归测试，语义与原 vendored Kotlin 标准路径一致），经 JNI 桥 `game.libraryPath` 供 getLibraryPath 优先调用；坐标非法、OptiFine 特殊库（需查 installer 文件）与 Rust 不可用时回退原 vendored 逻辑。
- 版本解析接缝第三块：语义版本比较迁到 Rust 自有实现（带回归测试，语义与原 vendored Kotlin 一致），经 JNI 桥 `game.compareSemanticVersion` 供 Fabric Loader 完整性检查优先调用，Rust 不可用时回退原 vendored 逻辑。
- 启动引擎接缝第四块：LWJGL jar 排序权重迁到 Rust 自有实现（带回归测试，语义与原 vendored Kotlin 一致），经 JNI 桥 `game.lwjglJarOrder` 供 LaunchArgs 优先调用，Rust 不可用时回退原 vendored 逻辑。

## [0.2.8] — 2026-12-22 — 许可证升级 GPL-3.0 第7条 a-f，移除初始条款与年龄验证

### 变更（Changed）

- **双轨授权**：承认 历史排除条款若属 GPLv3 第七条“进一步限制”可被下游自 GPL 授权剥离；该条款同时构成独立附加协议，以合同形式约束本项目原创代码。上游 ZalithLauncher2 等第三方代码版权不归本项目所有、无权附加 历史排除限制，仍按原许可证授权（LICENSE 第 10 条）。
- **商标与名称保护**：“zynovalauncher”“ZyNova”“ZNL” 名称与标识权利保留，不授予商标权（GPLv3 7(e)，LICENSE 第 9 条），与第 8 条改名标注并列。
- **robots.txt + TDM 保留**：仓库与网站新增 robots.txt 爬虫保留声明，`.well-known/tdmrep.json` 发布 EU DSM Art. 4(3) 机器可读文本与数据挖掘保留声明（LICENSE 第 11 条）。
- **贡献者协议**：新增 CONTRIBUTING.md，界定原创代码（受附加协议约束）与上游 GPL 代码范围，贡献即同意原创部分受 GPL-3.0 第7条 a-f 约束。
- 条款版本升为 GPL-3.0 第7条 a-f，LICENSE/README/docs/website/APK 内关于页条款全量同步。
- **移除初始条款与年龄验证**：zynova-Rust 不再走开头的条款三页和年龄验证，启动直达主页；许可证全文仍可在「设置 → 关于 → 开源与合规」查看。
- 版本 0.2.8（launcher versionCode 15），可覆盖安装 v0.2.7。

## [0.2.7] — 2026-12-22 — 许可证变更 GPL-3.0 第7条 a-f（历史口径已废止） 全量进软件内

### 变更（Changed）

- **许可证变更**：项目许可证由 GPL-3.0 变更为自创的 **历史排除许可（GPL-3.0 第7条 a-f（历史口径已废止））**，与原版 ZyNova 一致。（该历史排除口径已于 2026-12-30 删除。）附加条款第 8 条：第三方修改版本不得在名称中包含原程序名称 “zynovalauncher” 或其缩写 “ZNL”，也不得使用与官方名称相近、可能导致混淆的名称；所有第三方修改版本必须在程序启动页面或主界面中以明显方式标注其为“是zynova非官方修改版”。该标注要求只适用于第三方修改版，由 ZyNova 官方维护者发布的官方版不属于非官方修改版。非 OSI 认可的开源许可证，法律效力未经检验。LICENSE、文档/网站文本与软件内（见下）全量同步，随本版发布。
- **许可证全量进软件内**：关于页「开源与合规」板块、许可证全文页（应用内打开
  GPL-3.0 第7条 a-f（历史口径已废止） 全文，源自仓库 LICENSE）、初始条款三页（TERMS / LICENSES 附
  GPL-3.0 第7条 a-f（历史口径已废止） 中英双语告知，含 历史排除与第 8 条）全部更新为
  历史排除许可（GPL-3.0 第7条 a-f（历史口径已废止）），经 `scripts/patch_upstream.py` 在 CI
  注入，不改 vendored 上游源码。Rust 各 crate 的 Cargo license 元数据与全部
  自有源码头（.rs / 桥接 .kt / .slint）同步为 `LicenseRef-GPL-3.0 第7条 a-f（历史口径已废止）`。
  README / LICENSE 说明段 / 网站首页许可证段按「📜 License → 附加条款编号
  列表 → 引用开源项目」版式重排。
- **条款重新确认**：恢复初始页面流程（地区门仍跳过）。新用户走条款三页 +
  年龄验证；老用户因条款版本变更（`CURRENT_LEGAL_VERSION` 提升为
  `GPL-3.0 第7条 a-f（历史口径已废止）`）升级时重走三页重新确认，**年龄验证不重走**，已确认的年龄
  状态保留不重置；已确认新版条款后不再弹出。此前版本跳过首启引导、从未
  确认过年龄的用户，升级后需补走一次年龄验证（之后不再重走）。
- 版本 0.2.7（launcher versionCode 14），可覆盖安装 v0.2.6。**升级提示：
  老用户首次打开会重走初始条款三页重新确认（年龄验证不重走）**，确认后
  不再弹出，数据与设置保留。

## [0.2.6] — 2026-12-21 — UI 回滚（恢复上游默认视觉）

### 变更（Changed）

- **UI 视觉回滚**：按用户要求撤销 v0.2.3–v0.2.5 的液态玻璃改造
  （玻璃参数/默认背景色团/胶囊弹动/侧边栏抽屉/字体锁定/网站玻璃视觉），
  App 恢复上游默认 UI（默认背景、卡片、顶栏、设置侧边栏固定布局、默认字体），
  网站恢复六页简洁版。已手动改过模糊/玻璃强度等设置的老用户存档值仍生效，
  如需完全默认可在设置中重置或清数据。
- **保留非 UI 成果**：M2-M5 底层 Rust 化、品牌字样对齐、更新检查改查
  本项目 Release、数据迁移页移除、路径文案修复、正版登录共用原版配置。
- 版本 0.2.6（launcher versionCode 13），可覆盖安装 v0.2.5。

## [0.2.5] — 2026-12-21 — 视觉第三版（字体/去灰/自定义壁纸玻璃修复）

### 变更（Changed）

- **全局无衬线字体**：App 字阶显式锁定 FontFamily.SansSerif、标题字重
  Bold；网站换系统无衬线栈，标题 700 / 正文 400、行高 1.7。
- **卡片去灰**：卡片灰色基底不透明度默认 68→28，整屏 Surface 底色降为
  薄层，白 10% 玻璃叠层为主，背景色团透出来；顶栏/侧边栏选中态更透。
- **默认背景换大海+沙丘**：海蓝+沙金大块柔和色团，通透不暗淡；
  壁纸饱和度增强 1.55→1.7 倍，不发灰。
- **修复自定义壁纸时液态玻璃失效**：整屏灰色 Surface 曾盖住壁纸、
  背景模糊被不透明度门控、老存档旧默认值（模糊 0/不透明度 68+/强度 2）
  不迁移，三处一并修通并加一次性迁移；默认背景与自定义壁纸两条路径
  同样走实时模糊+饱和+白 10%+亮边+折射。
- **侧边栏滑动玻璃指示器**：设置侧边栏选中胶囊 spring 过冲滑动跟随、
  移动中拉伸形变，白 10% 玻璃 + 1dp 亮边；顶栏胶囊弹动同步加强。
- **侧边栏抽屉交互**：设置侧边栏改为覆盖式液态玻璃抽屉——左边缘右滑
  呼出、左滑或点空白收起；拖动 1:1 跟手、可中途打断反向拖；松手按
  位置与滑动速度判定展开/收起；弹簧阻尼比 0.75、中低刚度轻微过冲
  回弹；拖过最大宽度有橡皮筋阻力；分类列表上下滑动到顶/到底弹性
  回弹；图标点击轻微缩小 0.92 再弹回。收起时左边缘留玻璃小把手提示。
- **网站视觉重做**：克制深色底、低饱和柔和色团、单主色（蓝），
  按钮改玻璃单色，去艳蓝紫渐变；留白加大，移动端导航横滑不换行堆叠。
- 版本 0.2.5（launcher versionCode 12），可覆盖安装 v0.2.4。

## [0.2.4] — 2026-12-21 — 液态玻璃第二版（实时感 + 弹性导航）

### 变更（Changed）

- **液态玻璃第二版**（真机反馈第一版难受/没效果后重做）：默认背景模糊
  20→28（上限 36dp，低端机 16dp）、玻璃强度 9→12、背景不透明度 76→68；
  卡片玻璃叠白色 10% 层 + 1dp 亮边（顶部最亮）+ 左右边缘青/品红折射
  色散线 + 底部内侧暗边，带出玻璃厚度；顶栏/胶囊/播放器玻璃同步增强。
- **默认柔和彩色背景**：无自设壁纸时显示深蓝+粉紫大块径向色团
  （水面/云朵感），玻璃有内容可折射；自设壁纸不覆盖，壁纸叠加
  1.55 倍饱和度增强，模糊后颜色不发灰。
- **胶囊导航弹性形变**：选中胶囊 spring 过冲拉伸回弹（scaleX/scaleY
  反向 squash）、标签弹性展开、选中底色换白色玻璃 + 亮边，
  参考 Apple Music 液态玻璃导航。
- 已手动改过模糊/强度/不透明度的老用户默认值不生效，需在设置里
  手动调高或清数据看新效果。
- **移除数据迁移页**：新项目无上游老数据要迁，启动直达主页，
  不再每次打开都弹「迁移完成」。
- **修复品牌双重替换**：路径文案 `/ZyNova RustRust` 等双重命中残留
  已修，补丁替换顺序加占位保护，防二次命中。
- **正版登录共用原版配置**：上游 UI 与 Rust M5 账号共用原版 ZyNova 的
  微软 OAuth client ID（公共客户端），链路 device code→Xbox→XSTS→
  Minecraft token→profile 完整，保留正版登录 UI，待真机登录验收。
- 更新链排查：版本比较（去 v 前缀数字段比较）、APK 选择、忽略版本
  持久化、下载链接拼接均正常，装旧版可提示新版、最新版不误报。

## [0.2.3] — 2026-12-21 — 全局液态玻璃 + 品牌对齐

### 新增（Added）

- **全局液态玻璃**：默认开启背景模糊（20）与玻璃强度（9），首页按钮改液态
  玻璃材质；卡片/顶栏/胶囊导航玻璃改三段渐变（顶部高光→中部通透→底部收暗）
  + 更强描边 + 顶部高光线；背景层新增渐变遮罩，保障文字压亮壁纸的对比度。
  均为默认值调整，设置中仍可调；已手动改过的老用户不受影响。

- **项目网站**：`website/` 静态站（深色液态玻璃、中文），GitHub Pages 部署
  （`.github/workflows/pages.yml`，push main 且 `website/**` 变更时部署），
  已上线 <https://zzy89216-gif.github.io/zynova-Rust/>；多页面结构：
  首页 / 功能 / 架构 / 下载 / 指南 / 更新日志，统一导航与页脚。

### 修正（Fixed）

- **CI NDK 对齐 r30**：`ci.yml` 的 Android check 此前用 r27c，与
  android-build/release 的 r30 不一致，现全线对齐，避免 CI 绿而发版链出问题。
- **公有游戏目录名统一为 `ZyNovaRust`**：Rust 侧常量与平台层此前仍是
  `zynova-Rust`，与上游 UI 的 `PUBLIC_GAME_DIR_NAME` 不一致，现已对齐。
- 文档全面复查：修正 NativeActivity 入口、微软登录暂缓、本地无 clippy、
  测试计数、签名方式等过期表述。
- 全仓 `zynova` 字样核查：Release 说明、补丁脚本 docstring、代码注释中
  把本项目写成原版/目录写错之处修正；启动器品牌与 UA 改为 ZyNova Rust。
- **品牌字样全仓对齐**：上游 UI 字符串资源约 85 处与法律/引导文案品牌统一为
  ZyNova Rust、目录文案统一为 `ZyNovaRust`（上游 Discord 等归属保留）；
  AI 自我介绍、关于页、日志标签等可见文案同步对齐。
- **更新检查改查本项目 Release**：此前指向原版仓库，会提示安装原版更新，
  现改为检查 zynova-Rust 的 Release。
- 版本 0.2.3（launcher versionCode 10），可覆盖安装 v0.2.2。

## [0.2.2] — 2026-12-21 — M2-M5 底层 Rust 化

### 新增（Added）

- **M2 配置存储 Rust 化**：`KvStore`（TOML/原子写入/损坏隔离）+ JNI
  configGet/configSet + `RustConfig.kt`；六类设置单元（String/Boolean/
  Int/Long/Float/Enum）读 Rust 优先、MMKV 回退播种、双写兜底。
- **M3 下载引擎 Rust 化**：`bridge_api` 下载队列/状态/快照/控制 + JNI
  通用桥 `nativeBridgeCall` + `RustDownload.kt`（协程等待/进度 Flow）；
  上游单文件与批量下载优先 Rust 引擎，失败回退上游 Kotlin 引擎。
- **M4 版本/安装/实例 Rust 化**：版本清单 Rust 拉取+缓存（上游清单页
  优先使用）、原版安装任务（客户端/库/资产）入 Rust 引擎、实例
  CRUD/配置经 `RustGame.kt` 暴露，落盘布局与上游一致。
- **M5 账号/资源 Rust 化**：离线/微软设备码/authlib 账号仓 +
  `RustAccount.kt`（上游账号保存镜像同步）；Modrinth/CurseForge
  搜索/版本/安装经 `RustResource.kt` 暴露，安装入 Rust 下载引擎。
- 路线图议题 #1-#4（M2-M5）全部完成并关闭；CI 与 Android 构建全绿。
- 版本 0.2.2（launcher versionCode 9），可覆盖安装 v0.2.1。
  真机验收待进行（清单见 docs/TEST_REPORT.md）。

## [0.2.1] — 2026-12-21

### 修正（Fixed）

- **上游 UI 本地化（真机反馈三连修）**：
  - 跳过首启引导：地区门与年龄/条款 Onboarding 不再出现（面向已同意条款的用户）；
  - 公有游戏目录改为独立的 `ZyNovaRust`，不再与上游原版 App 的
    `/storage/emulated/0/ZyNova` 冲突；
  - 品牌指向本项目：应用名 `ZyNova Rust`、关于页「项目地址」与
    url_home 指向 `zzy89216-gif/zynova-Rust`。
- 版本 0.2.1（launcher versionCode 8），可覆盖安装 v0.2.0。

## [0.2.0] — 2026-12-21

### 变更（Changed）—— 架构反转

- **Android 端界面直接采用上游 ZyNova UI**（Compose，成熟且横屏原生）：
  补丁不再摘除 `SplashActivity` 的 LAUNCHER 入口，打开即上游完整体验；
  Rust/Slint 界面降级为开发面（NativeActivity 保留注册，可 adb 启动），
  桌面端开发循环不变。
- **Rust 底层服务挂载**：注入 `RustCore.kt`（bridge 包，复用上游 proguard keep），
  `ZLApplication.onCreate` 调用 `RustCore.init(this)` → 加载 `libzynova_android.so`
  → JNI `nativeInit` 保存 JVM 并以 App 私有目录初始化 Rust 路径体系；
  `nativeVersion` 回传底层版本（logcat 可见 `RustCore: init = true`）。
- **后续路线（逐模块 Rust 化，Compose UI 不动）**：配置存储 → 下载引擎 →
  版本清单/安装/实例 → 账号 → 资源搜索。
- 版本 0.2.0（launcher versionCode 7），可覆盖安装 v0.1.5。

## [0.1.5] — 2026-12-21

### 新增（Added）

- **横屏外壳（对齐上游 MainScreen / LauncherTopBar 范式）**：
  - 顶栏：左 ZyNova Rust 标题（非主页时带返回主页）+ 当前页面名 +
    右侧胶囊 Tab（版本/实例/下载/资源/文件/账号/AI/设置），选中态高亮；
  - 移除竖屏时代的底部导航与抽屉（上游横屏无此元素）；
  - 首页横屏双栏：左继续游玩 hero + 下载摘要，右快捷入口列，
    下方实例卡片流（含上次游玩与启动按钮，对齐 CardHomePage）；
  - 各内容页去重页头（顶栏已带标题），版本页 Tab + 搜索合并一行。
- manifest 本为 sensorLandscape，无需改动；版本 0.1.5（versionCode 6），
  可覆盖安装 v0.1.4。

## [0.1.4] — 2026-12-21

### 新增（Added）

- **UI 移植第一阶段（5 个阶段全部落地）**，对齐上游 ZyNova 启动器体验：
  - 首页：「继续游玩」hero 卡（按上次游玩倒序、一键启动）+ 实例速览条 +
    快捷入口网格（下载/资源/文件/AI）；
  - 实例管理：卡片化 + 启动 + 二次确认删除；
  - 版本管理：全部/正式版/快照/旧版筛选 Tab + 徽标配色 + 匹配计数；
  - 资源中心：卡片化 + 图标异步加载（先渲染列表后回填，带缓存去重）+
    本地模组启用/禁用切换按钮；
  - 设置页：外观/下载/网络 分组重构（对齐上游分屏结构）。
- 上游同步至 ZyNova 28.7.2（输入法/下载/启动修复）。

### 优化（Changed）

- 全部列表数据仍为事件驱动注入、零拷贝直取；搜索防抖与已安装缓存沿用；
  图标 RGBA 全局缓存去重；reduce-motion 动效令牌全站生效。
- 版本 0.1.4（launcher versionCode 5），可覆盖安装 v0.1.3。

## [0.1.3] — 2026-12-20

### 修复（Fixed）

- **v0.1.2 一打开就退出（`初始化应用目录失败: 无法确定应用数据目录`）**：
  v0.1.2 修复加载崩溃后，Rust 代码首次真正跑起来，暴露了一个一直存在但被此前
  加载崩溃掩盖的 bug：JNI 调用 `getExternalFilesDir(String)` 时没有传必需的
  String 参数（应显式传 null），调用失败又被静默吞掉，回退到 Android 上必为
  `None` 的 `dirs::data_dir()`，初始化失败后安全退出。
  修复：显式传 null 参数；失败时回退内部私有目录 `getFilesDir()`；
  获取失败改为记录日志而非静默吞掉。
- 版本号 0.1.3（launcher versionCode 4），可覆盖安装 v0.1.2。

## [0.1.2] — 2026-12-20

### 修复（Fixed）

- **重装 v0.1.1 后仍启动崩溃（UnsatisfiedLinkError: cannot locate symbol `_ZTVNSt6__ndk118basic_stringstream...`）**：
  真正根因：Slint 的 Android 后端硬依赖 **skia 渲染器，其官方预编译库由 rust-skia CI 用
  clang 21.0.0 编译**，引用了新版 libc++ 才有的 `__ndk1` 符号（`basic_stringstream`/
  `basic_stringbuf` vtable、`__hash_memory`、`__libcpp_verbose_abort` 等），
  而此前 APK 内打包的 `libc++_shared.so` 来自旧 NDK r25c（clang 14）——**不导出这些符号**，
  dlopen 启动核心库时即崩溃。与构建缓存无关，全量重编也无法避开。
  修复：构建全线切换 **NDK r30（30.0.16248370，clang 21）**，Rust 链接与 Gradle（ndkVersion）一致；
  r30 的 libc++_shared 符号是旧版超集（2339≥2282），上游引擎预编译库向后兼容。
  加固：Rust 链接加 `-Wl,--no-undefined`，任何缺符号在链接期即报错（不再拖到运行时 dlopen）；
  APK 打包后新增交叉校验（核心库的 C++ 符号必须可解析，缺一拒发）。
- **CI 构建失败（Keystore not found）**：vendored 上游时 `.gitignore` 的 `*.jks` 把签名 keystore 排除在仓库外。
  现改为：**加密后的 keystore 密文提交进仓库**（AES-256-CBC + PBKDF2），
  解密密钥仅存于 GitHub Actions Secrets（`JKS_PASS`），仓库公开页面不可见、无法解开；
  两个 workflow 在构建前用 secret 解密出 jks。
  升级 v0.1.2 仍用原 keystore 签名，可**覆盖安装** v0.1.1。
- **签名口令 Secret 错配**：`JKS_PASS` 与仓库密文不一致导致 `bad decrypt`，已用本地备份口令重设。

### 变更（Changed）

- **arm64-v8a 专属化**：本项目只发 v8a——删除上游多架构 JRE bin 包与 armeabi-v7a/x86/x86_64
  的 jniLibs；全部预编译 AAR（spirv-cross、lwjgl×2、kopper-zink、SDL、openal-soft）重打包为
  仅含 arm64-v8a（约省 225MB 死重），APK 与仓库同步瘦身；`.gitattributes` 将上游标记为
  vendored（语言统计回归 Rust）。
- **上游目录瘦身**：vendored 副本只保留构建所需文件（gradle/modules 等），
  删除 docs/website/i18n/meta/.github/说明文档（269 个文件）。
- **工程保障**：Rust 构建缓存换 prefix-key 隔离旧产物；ndk-build C 代码适配
  clang 21 / NDK r30（PAGE_SIZE、jint 转换）；新增结构化 Issue 模板（空白议题仅维护者可开）。
- 版本号 0.1.2（launcher versionCode 3）。

### 已知限制

- Slint 的 Android 端 skia 渲染代码经链接器 GC 后未进入核心库，UI 走软件渲染路径；
  GPU 渲染方案待后续版本验证。
- 本版本 CI 全绿且符号级复核通过（v0.1.1 的 5 个致命符号已消失），真机启动验收待做。

## [0.1.1] — 2026-12-19

### 修复（Fixed）

- **启动即崩溃**：Rust 动态库改用与上游引擎一致的 NDK r25c 构建，修复 `libc++_shared.so`（`__hash_one` 等符号）ABI 不匹配导致的 `UnsatisfiedLinkError`。
- **Android 安装 arm64 版本失败**：官方版本 JSON 在 aarch64 上只有 32 位 natives 时不再整体报错，跳过该库 natives（先已装 arm64 版由内置引擎提供）。
- **首启无存储权限崩溃/无法启动**：无「所有文件访问」时游戏目录回退私有 `base/games`；授权页用 Kotlin 桥在主线程打开（带备用入口）；安装/启动前检查权限并明确提示。
- **健壮性**：Android 入口与 `run()` 去掉会跨 FFI panic 的 `expect`，改为记录并安全退出；Kotlin 桥逐个运行时解包失败隔离；新增 Rust panic 钩子写入 logcat；Download 引擎 HEAD 探测大小 bug（此前导致空文件“完成”）；平台全局测试串行化。
- **游戏目录不再与上游共用**：公共游戏目录改为本项目独立的 `/storage/emulated/0/zynova-Rust`，由桥接切上游引擎的 GamePath 到该目录。
- **启动引擎缺少运行组件**：首次启动前同时解包上游 components（LWJGL 3.3.3/3.4.1、authlib-injector、Java agent 等），否则 JVM 缺 agent 无法启动。
- **启动调用用错 Context**：`runGame` 改用 Activity context，避免 `startActivity` 报错。
- **下载详情页作用错任务**：任务详情改为按同一快照索引定位，暂停/恢复/取消作用于所选任务；失败/取消/暂停也刷新下载历史。
- **设置页假按钮**：镜像开关、减弱动效、同时下载数、重试次数改为真实生效（并刷新显示）。
- **输入框被键盘遮挡**：NativeActivity 增加 `windowSoftInputMode="adjustResize"`。
- **文档**：新增 `docs/TEST_REPORT.md`；README / 架构 / 交接文档按 v0.1.1 现状重写。

## [0.1.0] — 2026-12-19

### 新增（Added）

- **工程骨架**：Cargo Workspace（13 个 crate）+ GitHub Actions（CI 双平台检查）。
- **zynova-core**：统一错误类型、事件总线、路径管理、路径穿越防护、上游链接集中管理。
- **zynova-config**：TOML 配置 + schema 版本迁移（v1→v2）+ 原子写入 + 损坏自愈（隔离现场/备份回滚）+ 0600 独立凭据存储（Debug 自动脱敏）。
- **zynova-network**：统一 HTTP 客户端（rustls）、主机健康度（EMA 延迟/成败）、镜像调度（BMCLAPI）、令牌桶限速、指数退避重试。
- **zynova-storage**：SQLite（WAL）+ schema 迁移 + 下载历史/实例/账号/AI 会话/资源缓存 DAO。
- **zynova-download**：统一下载引擎——优先级队列、多源探测、HTTP Range 分段并行、断点续传（`.part` + 元数据）、SHA-1 校验、磁盘预检、暂停/恢复/取消、SQLite 持久化与重启恢复、事件广播；附本地假 HTTP 服务器集成测试。
- **zynova-update**：更新链——GitHub Release 检查（6h 节流缓存）、版本比较、APK 下载接入下载引擎。
- **zynova-game**：版本清单拉取/解析（BMCLAPI 重写 9 条规则）、版本 JSON 宽容模型、规则求值（android→linux、aarch64 优先）、库与 natives（32 位明确报错）、资产任务（去重）、实例管理（目录布局 + config.json + 防穿越）、Java 发现与 Adoptium 安装（SHA-256 + tar.gz 解包）、启动命令构建（含 golden 测试）与真实进程 spawn。
- **zynova-mods**：Modrinth v2 客户端（缓存 + 限速）、CurseForge v1 客户端（Key 注入，缺失给指引）、`.mrpack` 整合包解析与安装计划、本地模组识别（fabric/quilt/forge）、资源包/光影管理、依赖解析（防环）。
- **zynova-auth**：离线账号（MD5 精确派生 UUID）、Microsoft 设备码全流程（v1 UI 暂不接入）、authlib-injector 外置登录、TokenRefresh 注册表、XErr/OAuth 错误码中文映射、令牌日志全脱敏。
- **zynova-ai**：OpenAI 兼容协议、自研增量 SSE 解析器、工具注册表（权限模式 + 校验 + 截断）、Agent 循环（轮数上限 + 取消）、会话持久化；Mock Provider 全链路测试。
- **zynova-ui**：Slint 设计系统（深色玻璃质感、蓝色强调、reduce-motion）+ 15 页面骨架 + 底部导航 + 抽屉。
- **zynova-platform**：平台桥接（桌面实现 + Android JNI：路径/SAF/通知/打开链接/Toast）。
- **zynova-app**：应用入口——服务装配、Tokio 多线程运行时、下载中心（事件合并刷新 + 暂停/继续/取消/详情）、设置读写、业务回调全面接线（见"新增"与"性能优化"）。
- **zynova-android**：Android 入口（NativeActivity + Slint 安卓后端 + 平台桥注册，包名 `com.zzy89216.zynovarust`，公共目录名 `zynova-Rust`）。
- **CI/CD**：`ci.yml`（fmt/clippy/test/check + Android arm64 编译检查）、`android-build.yml`（ARM64 APK 构建产物）、`release.yml`（tag 触发 Release + APK）。
- **文档**：README、架构说明（docs/ARCHITECTURE.md）、致谢清单（docs/CREDITS.md）、性能记录（docs/PERFORMANCE.md）、本更新日志、交接文档（docs/HANDOVER.md）。
- **app 全面接线（真实能力）**：版本列表（含磁盘清单缓存）、一键安装版本（版本 JSON/客户端/库/资产任务、自动建实例）、实例列表与启动、Modrinth/CurseForge 搜索与安装、本地模组启停、资源包/光影、文件管理（浏览/删除）、离线账号与第三方 authlib 登录（含昵称/服务器/账号/密码输入框）、AI 对话（流式 + 停止 + 会话持久化）、检查更新（下载 APK）、CurseForge Key 设置。
- **性能优化（见 docs/PERFORMANCE.md）**：事件合并刷新（空闲 0 次/秒，原 1 次/秒）、下载行模型原地更新 + 仅渲染 150 行（运行中优先）、版本清单 Arc 化 + 已安装缓存（去掉每次按键 700 次盘查）+ 输入防抖 120ms + 150 行上限 + 磁盘缓存（启动即显示）、设置写入去抖 350ms 并移出 UI 线程、AI 流式刷新节流 80ms、安装版本上千任务单事务批量入队、natives 解包复用已存在文件、去掉第三方登录多余 RTT、CI 增加性能基准输出。
- **Android 启动桥接（能玩的关键）**：上游 ZyNova/ZalithLauncher2 源码以 vendored 形式放在 `upstream/zynova/`（不修改上游代码，CI 构建时打补丁），CI 用 Gradle 构建整包 APK——包名 `com.zzy89216.zynovarust`，启动入口换成 Rust/Slint 的 NativeActivity，新增 Kotlin `ZynovaBridge.launchGame`（选择游戏目录 → 解包内置 JRE/JNA → 构建离线账号 → 调上游 `runGame` 启动游戏）；Rust 侧平台层新增 `launch_game`、`public_games_dir`、`ensure_external_storage`（引导「所有文件访问」权限）；游戏目录为本项目独立公共目录 `/storage/emulated/0/zynova-Rust`（不与上游共用文件夹；无权限时回退私有 `base/games`）。

### 变更（Changed）

- 所有提交以 `claude <claude@users.noreply.github.com>` 身份提交（仓库所有者要求）。
- 编译全部在 GitHub Actions 云端完成（设备性能受限，本机只写码与格式化）。

### 已知限制（Unfinished）

- Microsoft 登录：代码完整，UI 未接入（产品决策：v1 暂缓）。
- 游戏启动链：桌面真实启动；Android 端已接入上游启动引擎（首发 APK 验证中，首次启动需授予「所有文件访问」权限并解包内置 JRE）。
- Forge / NeoForge 安装：实验性未完成；整合包 CurseForge 格式解析为实验性声明。
- AI 工具集：注册表已就绪，具体工具（装版本/读日志等）待接线。
- 签名：当前 CI 出 debug 签名包，正式签名 keystore 走 Actions Secret（待配置）。

## 版本说明

- **v0.1.0**（2026-12-19）：首个 Release（`ZyNova.Rust-0.1.0.apk`）。APK 一启动因
  `libc++_shared` 符号缺失崩溃（NDK 版本不一致），请勿使用。
- **v0.1.1**（2026-12-19）：修复上述崩溃（NDK r25c 对齐）、补组件解包与启动 context、
  独立游戏目录、健壮性与界面修复。推荐使用（`ZyNova.Rust-0.1.1.apk`）。
- 内部 crate 版本统一走 workspace，发版打 tag `vX.Y.Z` 触发 release.yml。
- 已知限制见各版本「已知限制」章节与 [docs/TEST_REPORT.md](docs/TEST_REPORT.md)。
