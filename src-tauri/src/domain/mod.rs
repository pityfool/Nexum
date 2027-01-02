//! 领域层：平台身份、会话模型和错误类型。这里只表达业务语义，不接触文件系统或平台实现。

pub mod error;
pub mod platform;
pub mod session;
pub(crate) mod transcript;
