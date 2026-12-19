# 致谢与上游项目（Credits）

zynova-Rust 是独立实现的 Rust 重构项目，但它站在这些项目的肩膀上。
按 GPL-3.0 要求，此处列出全部上游与参考项目。

## 直接上游

| 项目 | 链接 | 关系 |
| --- | --- | --- |
| ZyNova（原版） | <https://github.com/zzy89216-gif/zynova> | 功能设计参考，本项目的直接前身；其 Android 启动引擎以只读 submodule 形式随 APK 分发（GPL-3.0） |
| ZalithLauncher2 | <https://github.com/ZalithLauncher/ZalithLauncher2> | 启动链路参考（GPL-3.0） |
| PojavLauncher | <https://github.com/PojavLauncherTeam/PojavLauncher> | Android MC 启动技术源头 |
| Terracotta | <https://github.com/burningtnt/Terracotta> | 联机能力参考 |

## 渲染器（启动链兼容目标）

- MobileGlues — <https://github.com/MobileGL-Dev/MobileGlue>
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

- 本项目以 **GPL-3.0** 发布（见根目录 [LICENSE](../LICENSE)）。
- 由于启动链路链接 GPL-3.0 上游组件（`upstream/zynova`，未修改上游源码，
  仅在 CI 中打补丁构建），整个 APK 分发须遵循 GPL-3.0；对应源码在
  <https://github.com/zzy89216-gif/zynova> 与 <https://github.com/zzy89216-gif/zynova-Rust>。
- 所有链接常量集中在 `crates/zynova-core/src/links.rs`，关于页与文档共用。
