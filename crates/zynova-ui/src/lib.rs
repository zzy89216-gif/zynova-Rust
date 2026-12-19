//! zynova-ui：Slint 界面。
//!
//! 设计语言：深色优先、蓝色强调、液态玻璃质感（半透明层 + 细边框 + 大圆角）。
//! 所有页面在此 crate 编译，数据通过回调 / 属性由 zynova-app 注入，
//! UI 不直接依赖任何业务 crate（保持可测试与可移植）。

slint::include_modules!();
