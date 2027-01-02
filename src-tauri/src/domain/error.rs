use std::fmt;

/// 应用与端口共用的错误分类。平台适配器负责补充上下文，命令层负责稳定序列化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    InvalidInput(String),
    NotFound(String),
    Unsupported(String),
    Conflict(String),
    Storage(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(message)
            | Self::NotFound(message)
            | Self::Unsupported(message)
            | Self::Conflict(message)
            | Self::Storage(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for AppError {}
