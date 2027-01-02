use std::fmt;

use serde::{Serialize, Serializer};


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

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl From<String> for AppError {
    fn from(value: String) -> Self {
        Self::Storage(value)
    }
}

/// 命令边界的统一错误契约。当前保持 Tauri 既有字符串 wire 格式，领域与端口使用 `AppError`。
pub type CommandError = String;
pub type CommandResult<T> = Result<T, CommandError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_error_keeps_wire_string_contract() {
        let error = CommandError::from("failed");
        assert_eq!(serde_json::to_string(&error).unwrap(), "\"failed\"");
        assert_eq!(error, "failed");
    }

    #[test]
    fn structured_error_keeps_wire_string_contract() {
        let error = AppError::InvalidInput("bad input".to_string());
        assert_eq!(serde_json::to_string(&error).unwrap(), "\"bad input\"");
    }
}
