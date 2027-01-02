//! AI Agent 平台切片。
//!
//! `core` 只放多个 Agent 共用的基础设施；具体存储格式与版本差异留在各平台模块。

pub(crate) mod claude_code;
pub(crate) mod codex;
pub(crate) mod copilot;
pub(crate) mod core;
pub(crate) mod agy;
pub(crate) mod accounts;
pub(crate) mod dsh;
pub(crate) mod gemini;
pub(crate) mod grok;
pub(crate) mod hermes;
pub(crate) mod kimi;
pub(crate) mod mcode;
pub(crate) mod openclaw;
pub(crate) mod opencode;
pub(crate) mod pi;
pub(crate) mod storage;
pub(crate) mod zcode;
