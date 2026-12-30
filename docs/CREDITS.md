# 致谢与上游项目（Credits）

zynova-Rust 是 ZyNova 官方 Rust 版，由 ZyNova 官方维护者 zzy 维护，是独立实现的 Rust 重构项目，但它站在这些项目的肩膀上。
按 GPL-3.0 + 第7条 a-f 附加条款要求，此处列出全部上游与参考项目。

## 直接上游

| 项目 | 链接 | 关系 |
| --- | --- | --- |
| ZyNova（原版） | <https://github.com/zzy89216-gif/zynova> | 功能设计参考，本项目的直接前身；其 Android 启动引擎源码以 vendored 形式随本仓库分发（`upstream/zynova/`，原样未改，GPL-3.0；整包分发遵循 GPL-3.0 + 第7条 a-f 附加条款） |
| ZalithLauncher2 | <https://github.com/ZalithLauncher/ZalithLauncher2> | 启动链路参考（GPL-3.0） |
| PojavLauncher | <https://github.com/PojavLauncherTeam/PojavLauncher> | Android MC 启动技术源头 |
| Terracotta | <https://github.com/burningtnt/Terracotta> | 联机能力参考 |

## 渲染器（启动链兼容目标）

- MobileGlues — <https://github.com/MobileGL-Dev/MobileGlues>
- Ironized Zink — <https://github.com/GoyDevv/IronizedZink>
- LTW — <https://github.com/layou233/LTWRendererPlugin>

## 社区与资源平台

- ZyNova 官网 — <https://zynova-launcher.pages.dev/>
- ZalithLauncher2 官网 — <https://www.zalithlauncher.cn/>
- ZyNova Discord — <https://discord.gg/dbHTApYNYJ>
- ZyNova X — <https://x.com/ZyNovaProject>
- 爱发电（支持原作者 hizzy） — <https://afdian.com/a/hizzy>
- Modrinth — <https://modrinth.com/>
- CurseForge — <https://www.curseforge.com/>

## 许可证说明

- 本项目以 **GPL-3.0 + 第7条 a-f 附加条款** 发布（见根目录 [LICENSE](../LICENSE)）。任何人均可按 GPL-3.0 + 第7条 a-f 附加条款使用。附加条款第 8 条：第三方修改版本不得在名称中包含原程序名称 “zynovalauncher” 或其缩写 “ZNL”，也不得使用与官方名称相近、可能导致混淆的名称；所有第三方修改版本必须在程序启动页面或主界面中以明显方式标注其为“是zynova非官方修改版”。该标注要求只适用于第三方修改版，由 ZyNova 官方维护者发布的官方版（包括本项目）不属于非官方修改版。第 9 条商标与名称权利保留（GPLv3 7(e)）；第 10 条双轨授权（上游代码保留原许可证）；附加条款为第7条 a-f。非 OSI 认可的开源许可证，法律效力未经检验。
- 由于启动链路链接 GPL-3.0 上游组件（`upstream/zynova/`，原样导入未修改，
  仅在 CI 构建时打补丁），整个 APK 分发须遵循 GPL-3.0 + 第7条 a-f 附加条款；上游原始仓库：
  <https://github.com/zzy89216-gif/zynova>。
- 所有链接常量集中在 `crates/zynova-core/src/links.rs`，关于页与文档共用。
