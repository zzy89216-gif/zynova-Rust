# 上游同步记录

- 上游：zzy89216-gif/ZyNova（只读，绝不推回）
- 同步提交：f9fe31a（2026-12-30，版本 28.9.0）
- vendored 位置：upstream/zynova/（只留构建文件与 modules；排除 docs/website/i18n/meta/.github、非 arm64 jniLibs 与 JRE 包、明文 jks；保留本仓 jks.enc 与 arm64 重打包 AAR）
- 补丁脚本已适配三棵树源码分离与 onboardingIsMinor 默认值。
