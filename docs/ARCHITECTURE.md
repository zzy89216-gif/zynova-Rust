# zynova-Rust 架构说明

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

## 诚实状态

本文件随开发进度更新。未实现的能力一律标注"未实现"，不用占位代码冒充完成。
