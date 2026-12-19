# zynova-Rust

ZyNova Launcher 的 Rust 完整重构版：用 Rust 重新实现启动器的 UI、下载引擎、配置系统、
Minecraft 游戏管理、账号、AI 助手等全部核心能力，面向 Android（同时支持桌面运行）。

> 本项目是 [ZyNova](https://github.com/zzy89216-gif/zynova)（基于 ZalithLauncher2）的
> 独立重构，参考其功能设计但不复制其代码实现。遵循 **GPL-3.0** 许可证开源。

## 项目状态（诚实清单）

| 阶段 | 内容 | 状态 |
| --- | --- | --- |
| 1 | Cargo Workspace 骨架 + CI 流水线 | ✅ 进行中 |
| 2 | 下载引擎 / 配置系统 / 网络层 / 存储层 | 🚧 开发中 |
| 3 | Slint UI（15 个页面）+ 设计系统 | ⬜ 未开始 |
| 4 | Minecraft 版本与实例管理 | ⬜ 未开始 |
| 5 | 账号 / AI 助手 / Modrinth & CurseForge | ⬜ 未开始 |
| 6 | Android 桥接 + APK 构建 | ⬜ 未开始 |
| 7 | 统一 Bug 修复 + 测试报告 | ⬜ 未开始 |

## 架构

Cargo Workspace，模块化 crate（详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)）：

- `zynova-core` 应用核心：错误类型、事件总线、路径与安全校验
- `zynova-config` 配置：TOML + 版本迁移 + 原子写入 + 独立凭据存储
- `zynova-network` 网络：HTTP 客户端、镜像调度、主机健康度、限速与重试
- `zynova-download` 下载引擎：队列、并发、分段断点续传、校验、事件通知
- `zynova-storage` 存储：SQLite + 迁移 + 各类数据访问

## 构建

```bash
cargo check --workspace      # 编译检查
cargo test --workspace       # 全部测试
cargo clippy --workspace --all-targets -- -D warnings   # 静态检查
```

Android 版通过 GitHub Actions 构建（见 `.github/workflows/`）。

## 许可证

GPL-3.0。上游项目：

- [ZyNova](https://github.com/zzy89216-gif/zynova) — 功能设计参考（GPL-3.0）
- [ZalithLauncher2](https://github.com/ZalithLauncher2/ZalithLauncher2) — 启动链路参考（GPL-3.0）
