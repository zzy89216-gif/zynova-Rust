// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! Release 数据模型与版本比较。

use serde::Deserialize;

/// Release 附件。
#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub download_url: String,
    pub size: u64,
}

/// 一个 GitHub Release。
#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
    #[serde(rename = "html_url")]
    pub page_url: String,
}

impl ReleaseInfo {
    /// 版本号（去掉 v 前缀）。
    pub fn version(&self) -> String {
        self.tag_name
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string()
    }

    /// 找到 APK 附件。
    pub fn apk_asset(&self) -> Option<&ReleaseAsset> {
        self.assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(".apk"))
    }

    /// 更新说明（没有就用 Release 名）。
    pub fn notes(&self) -> String {
        self.body
            .clone()
            .or_else(|| self.name.clone())
            .unwrap_or_default()
    }
}

/// 解析 "1.2.3" / "v1.2.3-rc1"，只比较 主.次.补丁。
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches(['v', 'V']);
    let core = core.split(['-', '+']).next()?;
    let mut it = core.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    let patch = it.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// `candidate` 是否比 `current` 新。任一版本解析失败则视为"不更新"。
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (parse_version(current), parse_version(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_versions() {
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("v0.10.0"), Some((0, 10, 0)));
        assert_eq!(parse_version("V2.0.0-rc1"), Some((2, 0, 0)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("abc"), None);
    }

    #[test]
    fn newer_comparisons() {
        assert!(is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("0.9.9", "0.10.0"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("1.0.0", "0.9.0"));
        assert!(!is_newer("1.0.0", "garbage"));
    }

    #[test]
    fn parse_release_fixture() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "name": "ZyNova Rust 0.2.0",
            "body": "修复下载引擎若干问题",
            "prerelease": false,
            "html_url": "https://github.com/zzy89216-gif/zynova-Rust/releases/v0.2.0",
            "assets": [
                {
                    "name": "zynova-rust-0.2.0-arm64.apk",
                    "browser_download_url": "https://github.com/zzy89216-gif/zynova-Rust/releases/download/v0.2.0/zynova-rust-0.2.0-arm64.apk",
                    "size": 52428800
                }
            ]
        }"#;
        let info: ReleaseInfo = serde_json::from_str(json).unwrap();
        assert_eq!(info.version(), "0.2.0");
        let apk = info.apk_asset().unwrap();
        assert!(apk.name.ends_with(".apk"));
        assert_eq!(apk.size, 52428800);
        assert!(info.notes().contains("修复"));
    }

    #[test]
    fn release_without_apk() {
        let json = r#"{
            "tag_name": "v0.0.1",
            "html_url": "https://x",
            "assets": [ { "name": "src.zip", "browser_download_url": "https://x/src.zip", "size": 1 } ]
        }"#;
        let info: ReleaseInfo = serde_json::from_str(json).unwrap();
        assert!(info.apk_asset().is_none());
    }
}
