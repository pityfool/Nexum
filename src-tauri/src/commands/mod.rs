//! Tauri 命令层：按领域拆分的薄传输适配器。

use serde::Deserialize;
use serde_json::{json, Value};

use crate::domain::error::AppError;
use crate::application::settings;
use crate::application::updates;
use crate::infrastructure::system::opener;
use crate::platforms::workbuddy::accounts::{self, migrate, switch};
use crate::platforms::workbuddy::{paths, sessions, spaces};

mod account_commands;
mod agent_sessions;
mod cross;
mod models;
mod oauth;
mod system;
mod tool_spaces;
mod tools;
mod workbuddy;

pub use account_commands::*;
pub use agent_sessions::*;
pub use cross::*;
pub use models::*;
pub use oauth::*;
pub use system::*;
pub use tool_spaces::*;
pub use tools::*;
pub use workbuddy::*;
async fn run_blocking_app<T, F>(f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let result = tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Storage(format!("后台任务执行失败: {e}")))?;
    result.map_err(AppError::from)
}
