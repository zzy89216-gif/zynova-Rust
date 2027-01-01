# 协作者规则（面向 AI 与人类贡献者）

## ⛔ 红线一：原仓库绝对只读

- **严禁以任何方式改动上游仓库** [`zzy89216-gif/zynova`](https://github.com/zzy89216-gif/zynova)
  与 [`zzy89216-gif/ZyNova`](https://github.com/zzy89216-gif/ZyNova)：
  不 push、不开分支、不发 issue/PR、不改设置、不删东西。
- 允许的上游交互只有**只读**：`git clone`（临时目录如 /tmp）、`fetch`、读文件、API 读。
- 同步上游更新的唯一正确姿势：
  1. /tmp 只读克隆上游 →
  2. 与本仓库 `upstream/zynova/`（vendored 副本）比对 →
  3. 把构建所需的变更**拷贝进本仓库**（保留本仓库政策：只留构建所需文件、
     只发 arm64-v8a、keystore 密文不覆盖）→
  4. 提交并推送到 `zzy89216-gif/zynova-Rust`。

## ⛔ 红线二：vendored 目录政策

- `upstream/zynova/` 只保留构建所需文件（gradle/modules/settings 等），
  docs/website/i18n/meta/.github/说明文档不进本仓库。
- 只发 **arm64-v8a**：非 v8a 的 JRE bin 包、jniLibs 不入库；AAR 重打包为 v8a 专属。
- `modules/ZalithLauncher/zalith_launcher_debug.jks.enc` 是本仓库唯一 keystore 凭据，
  口令只存 GitHub Actions Secret `JKS_PASS`；上游若带明文 jks 一律不同步进来。

## 构建与发布

- 全云端编译：GitHub Actions（ci.yml 检查、android-build.yml 手动出包、
  release.yml 打 `v*` tag 发版、pages.yml 部署 `website/` 静态站）。
- NDK 全线 r30（ci.yml 的 Android check 与 android-build/release 一致，
  避免工具链不一致导致 CI 绿而发版链出问题）。
- APK 交叉校验是发布守门员：核心库的 C++ 符号必须能被 APK 内 libc++_shared
  ∪ bionic 解析，缺一拒发。

> 更新提醒：本仓库更新（发版、版本或项目状态变化）时，记得同步更新 zhou 的 GitHub 个人主页（`zzy89216-gif/zzy89216-gif` Profile README）。

## 状态口径与文档同步

- 当前口径：v0.2.8 未发新版、未真机验证；vendored 同步上游 28.9.5（上游最新正式版 28.9.9 未整包跟进，仅 Discord 修复单独同步）；接缝迁 Rust 至第三十二块；Discord 状态实验性已配未发版。README 顶部加粗实验性警告保留，官方 Rust 版口径不变。
- 改状态须同步 README、CHANGELOG、docs/（HANDOVER/ARCHITECTURE/UPSTREAM_SYNC/TEST_REPORT）与 website/，历史条目不改写成现行口径。
- 所有 Git 分支永不删（本地远端、已合并的也不删）；并行开发先拉最新 main，改动走 PR、检查全绿再合并，不覆盖他人未合并工作。
