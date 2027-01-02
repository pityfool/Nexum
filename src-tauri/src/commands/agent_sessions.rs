use super::*;

/// 列出某个应用（AI 工具）的会话（正常 + 回收站）；`tool` 为空时列出全部工具。
#[tauri::command]
pub async fn agent_sessions_list(tool: Option<String>, dirs: Option<Vec<String>>) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::agent_service::list_for_dirs(tool.as_deref(), dirs.as_deref())).await
}

/// 读取某条会话的正文（游标分页：默认最新一页，`before` 向前翻页）。
#[tauri::command]
pub async fn agent_session_transcript(
    tool: String,
    sid: String,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::agent_service::transcript(&tool, &sid, before, limit)).await
}

/// 修改会话资产（自定义标题 / 置顶）。
#[tauri::command]
pub async fn agent_session_update(tool: String, sid: String, patch: Value) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::agent_service::update(&tool, &sid, &patch)).await
}

/// 修改会话标题：有原生标题字段的工具写回其原始会话存储（先备份），其余落本地覆盖层。
#[tauri::command]
pub async fn agent_session_set_title(tool: String, sid: String, title: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::agent_service::set_title(&tool, &sid, &title)).await
}

/// 修改会话的工作目录（= 所属空间）：真正改写该工具原始会话存储里的工作目录字段。
#[tauri::command]
pub async fn agent_session_set_workspace(
    tool: String,
    sid: String,
    workspace: String,
) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::agent_service::set_workspace(&tool, &sid, &workspace)).await
}

/// 删除会话资产：软删移入回收站，或彻底删除（先备份）。
#[tauri::command]
pub async fn agent_sessions_delete(ids: Vec<String>, hard: Option<bool>) -> Result<Value, AppError> {
    let hard = hard.unwrap_or(false);
    run_blocking_app(move || crate::application::sessions::agent_service::delete(&ids, hard)).await
}

/// 从回收站恢复会话资产。
#[tauri::command]
pub async fn agent_sessions_restore(ids: Vec<String>) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::agent_service::restore(&ids)).await
}

/// AI 工具会话去重预览（只读扫描正文指纹，不改写平台数据）。
#[tauri::command]
pub async fn agent_sessions_dedup_preview(tool: Option<String>) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::dedup::agent_preview(tool.as_deref())).await
}

/// AI 工具会话去重执行：每组保留最新活跃一份，其余移入回收站（各平台软删前各自备份）。
#[tauri::command]
pub async fn agent_sessions_dedup_run(tool: Option<String>) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::dedup::agent_run(tool.as_deref())).await
}

// ---------------------------------------------------------------------------
