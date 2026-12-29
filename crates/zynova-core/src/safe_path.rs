// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 路径安全：防止路径穿越（例如 `../` 把文件写到数据目录之外）。
//!
//! 所有接受用户或远程数据给出的相对路径的落盘操作，都必须先过这里的校验。

use std::path::{Component, Path, PathBuf};

use crate::error::{CoreError, CoreResult};

/// 校验 `candidate` 是否位于 `base` 之内，返回词法规范化后的路径。
///
/// - 绝对路径：必须以 `base` 开头。
/// - 相对路径：拼接到 `base` 后再校验。
/// - 不解析符号链接（纯词法检查）；对不受信任数据建议配合 `canonicalize` 使用。
pub fn ensure_within(base: &Path, candidate: &Path) -> CoreResult<PathBuf> {
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        base.join(candidate)
    };
    let normalized = normalize(&joined);
    let base_normalized = normalize(base);
    if normalized.starts_with(&base_normalized) {
        Ok(normalized)
    } else {
        Err(CoreError::UnsafePath(candidate.display().to_string()))
    }
}

/// 不依赖文件系统存在的路径规范化：消除 `.` 与 `..`（纯词法）。
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn base() -> PathBuf {
        PathBuf::from("/data/zynova")
    }

    #[test]
    #[cfg(unix)]
    fn simple_relative_ok() {
        let p = ensure_within(&base(), Path::new("games/a.jar")).unwrap();
        assert_eq!(p, PathBuf::from("/data/zynova/games/a.jar"));
    }

    #[test]
    #[cfg(unix)]
    fn traversal_rejected() {
        assert!(ensure_within(&base(), Path::new("../etc/passwd")).is_err());
        assert!(ensure_within(&base(), Path::new("games/../../etc/passwd")).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn absolute_inside_ok_outside_rejected() {
        assert!(ensure_within(&base(), Path::new("/data/zynova/cache/x")).is_ok());
        assert!(ensure_within(&base(), Path::new("/etc/passwd")).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn dot_segments_removed() {
        let p = ensure_within(&base(), Path::new("./games/./a.jar")).unwrap();
        assert_eq!(p, PathBuf::from("/data/zynova/games/a.jar"));
    }
}
