// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 统一错误类型。

use thiserror::Error;

/// 全局统一错误。各领域模块的错误通过 `From` 转换进来，
/// 也可以用领域变体携带字符串信息向上传递。
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    #[error("配置错误: {0}")]
    Config(String),

    #[error("网络错误: {0}")]
    Network(String),

    #[error("下载错误: {0}")]
    Download(String),

    #[error("存储错误: {0}")]
    Storage(String),

    #[error("游戏管理错误: {0}")]
    Game(String),

    #[error("认证错误: {0}")]
    Auth(String),

    #[error("AI 错误: {0}")]
    Ai(String),

    #[error("路径不安全（已拒绝）: {0}")]
    UnsafePath(String),

    #[error("平台接口错误: {0}")]
    Platform(String),

    #[error("任务已取消")]
    Canceled,
}

impl CoreError {
    /// 便捷构造：网络类错误。
    pub fn network(msg: impl Into<String>) -> Self {
        CoreError::Network(msg.into())
    }

    /// 便捷构造：下载类错误。
    pub fn download(msg: impl Into<String>) -> Self {
        CoreError::Download(msg.into())
    }

    /// 便捷构造：游戏类错误。
    pub fn game(msg: impl Into<String>) -> Self {
        CoreError::Game(msg.into())
    }

    /// 便捷构造：认证类错误。
    pub fn auth(msg: impl Into<String>) -> Self {
        CoreError::Auth(msg.into())
    }

    /// 便捷构造：AI 类错误。
    pub fn ai(msg: impl Into<String>) -> Self {
        CoreError::Ai(msg.into())
    }

    /// 便捷构造：存储类错误。
    pub fn storage(msg: impl Into<String>) -> Self {
        CoreError::Storage(msg.into())
    }

    /// 便捷构造：平台（Android 桥接等）错误。
    pub fn platform(msg: impl Into<String>) -> Self {
        CoreError::Platform(msg.into())
    }
}

/// 全局统一结果别名。
pub type CoreResult<T> = Result<T, CoreError>;

#[cfg(feature = "reqwest")]
impl From<reqwest::Error> for CoreError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            CoreError::network(format!("请求超时: {e}"))
        } else if e.is_connect() {
            CoreError::network(format!("连接失败: {e}"))
        } else if e.is_request() {
            CoreError::network(format!("请求错误: {e}"))
        } else {
            CoreError::network(e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_contains_context() {
        let e = CoreError::download("文件校验失败");
        assert!(e.to_string().contains("文件校验失败"));
    }

    #[test]
    fn io_error_converts() {
        let e: CoreError = std::io::Error::new(std::io::ErrorKind::NotFound, "missing").into();
        assert!(matches!(e, CoreError::Io(_)));
    }
}
