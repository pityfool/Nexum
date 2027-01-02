//! AI Agent 平台切片。
//!
//! `core` 只放多个 Agent 共用的基础设施；具体存储格式与版本差异留在各平台模块。

pub(crate) mod claude_code;
pub(crate) mod codex;
pub(crate) mod core;
pub(crate) mod storage;
pub(crate) mod zcode;
