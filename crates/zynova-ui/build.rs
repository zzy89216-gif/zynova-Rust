// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 编译 .slint 界面描述为 Rust 代码。

fn main() {
    slint_build::compile("ui/app.slint").expect("Slint 编译失败");
}
