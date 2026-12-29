// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 通用小工具。

use std::time::{SystemTime, UNIX_EPOCH};

/// 把字节数格式化成人可读的大小（B / KB / MB / GB）。
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// 把速度（字节/秒）格式化成人可读的形式。
pub fn human_speed(bytes_per_sec: f64) -> String {
    if bytes_per_sec < 0.0 || !bytes_per_sec.is_finite() {
        return "--".into();
    }
    format!("{}/s", human_size(bytes_per_sec as u64))
}

/// 当前 Unix 毫秒时间戳。
pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn speeds() {
        assert_eq!(human_speed(-1.0), "--");
        assert_eq!(human_speed(f64::NAN), "--");
        assert!(human_speed(1500.0).ends_with("/s"));
    }

    #[test]
    fn now_is_sane() {
        assert!(now_millis() > 1_700_000_000_000);
    }
}
