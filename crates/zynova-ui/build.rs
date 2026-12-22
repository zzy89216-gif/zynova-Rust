// SPDX-License-Identifier: LicenseRef-GPLNC-1.0
//! 编译 .slint 界面描述为 Rust 代码。

fn main() {
    slint_build::compile("ui/app.slint").expect("Slint 编译失败");
}
