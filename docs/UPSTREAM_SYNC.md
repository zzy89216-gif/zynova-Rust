# 上游同步记录

- 上游：zzy89216-gif/ZyNova（只读，绝不推回）
- 同步版本：上游 ZyNova 28.9.5 正式版（2027-01-01 同步；此前为 f9fe31a，2026-12-30，版本 28.9.0）
- 本 Rust 版仍为 v0.2.8，同步后尚未发新版、未真机验证；启动引擎与加载器安装接缝小块已迁至第二十七块（桥优先、回退 vendored），Compose UI、启动引擎主体、渲染器与 JRE 仍为 vendored 原版，远未脱离原版
- vendored 位置：upstream/zynova/（只留构建文件与 modules；排除 docs/website/i18n/meta/.github、非 arm64 jniLibs 与 JRE 包、明文 jks；保留本仓 jks.enc 与 arm64 重打包 AAR）
- 补丁脚本已适配三棵树源码分离与 onboardingIsMinor 默认值。
