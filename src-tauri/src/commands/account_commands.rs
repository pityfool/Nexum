use super::*;

/// 列出某工具保存的账号档案、当前生效账号与账号相关文件清单。
#[tauri::command]
pub async fn agent_accounts_list(tool: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::agents::accounts::list(&tool)).await
}

/// 把本机当前登录 / 配置捕获为一份账号档案。
#[tauri::command]
pub async fn agent_account_capture(
    tool: String,
    name: String,
    note: String,
) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::agents::accounts::capture(&tool, &name, &note)).await
}

/// 切换到指定账号档案：先备份本机当前文件，再整体写回目标档案。
#[tauri::command]
pub async fn agent_account_switch(tool: String, id: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::agents::accounts::switch(&tool, &id)).await
}

/// 修改账号名称 / 备注。
#[tauri::command]
pub async fn agent_account_update(
    tool: String,
    id: String,
    name: Option<String>,
    note: Option<String>,
) -> Result<Value, AppError> {
    run_blocking_app(move || {
        crate::platforms::agents::accounts::update(&tool, &id, name.as_deref(), note.as_deref())
    })
    .await
}

/// 用本机当前登录 / 配置更新指定账号档案的快照。
#[tauri::command]
pub async fn agent_account_recapture(tool: String, id: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::agents::accounts::recapture(&tool, &id)).await
}

/// 删除账号档案（只删 Nexum 保存的快照，不改动本机当前登录 / 配置）。
#[tauri::command]
pub async fn agent_account_remove(tool: String, id: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::agents::accounts::remove(&tool, &id)).await
}

/// 联网校验 AI 工具账号档案保存的凭据是否仍有效（只读 GET，仅访问平台官方接口）。
#[tauri::command]
pub async fn agent_account_probe(tool: String, id: String) -> Result<Value, AppError> {
    crate::infrastructure::credentials::probe::probe_tool(&tool, &id)
        .await
        .map_err(AppError::from)
}

/// 联网校验 WorkBuddy 账号库中某账号的登录凭据是否仍有效（只读 GET，仅访问平台官方接口）。
#[tauri::command]
pub async fn account_probe(uid: String) -> Result<Value, AppError> {
    crate::infrastructure::credentials::probe::probe_workbuddy(&uid)
        .await
        .map_err(AppError::from)
}

// ---------------------------------------------------------------------------
