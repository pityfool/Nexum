//! CodeBuddy 扩展（VS Code / IDE）的存储切片。
//!
//! 本模块只拥有 CodeBuddy 自身的目录约定、旧版历史读取、5.1 JSONL 转换与迁移逻辑，
//! 不依赖 `tool_sessions` 的私有类型。宿主通过 `V51Env` 注入路径与备份开关。

#![allow(dead_code)] // 迁移已接线；其余读写/索引辅助随 CRUD 编排接线逐步启用。

pub(crate) mod index;
pub(crate) mod jsonl;
pub(crate) mod legacy;
pub(crate) mod migrate;
pub(crate) mod ext_lifecycle;
pub(crate) mod ext_ops;
pub(crate) mod ext_read;
pub(crate) mod ext_write;
pub(crate) mod cli_lifecycle;
pub(crate) mod cli_ops;
pub(crate) mod cli_read;
pub(crate) mod cli_write;
pub(crate) mod accounts;
pub(crate) mod session_service;
pub(crate) mod paths;
mod sqlite;
mod state;
pub(crate) mod workspace;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod ext_ops_tests;
#[cfg(test)]
mod cli_ops_tests;

/// 当前毫秒时间戳；由切片内部使用，避免依赖宿主的时间函数。
pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
