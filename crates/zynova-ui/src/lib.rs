// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! zynova-ui：Slint 界面。
//!
//! 设计语言：深色优先、蓝色强调、液态玻璃质感（半透明层 + 细边框 + 大圆角）。
//! 所有页面在此 crate 编译，数据通过回调 / 属性由 zynova-app 注入，
//! UI 不直接依赖任何业务 crate（保持可测试与可移植）。

// 生成代码中，Slint 会为"未设置处理器的回调"生成 todo!()，
// 对本 crate 豁免该 lint（手写代码仍禁止 todo）。
#![allow(clippy::todo)]

slint::include_modules!();
