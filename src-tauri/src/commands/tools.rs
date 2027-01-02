use super::*;

/// CodeBuddy IDE（国内版 / 国际版）安装、运行、登录状态。
#[tauri::command]
pub async fn codebuddy_ide_status() -> Result<Value, AppError> {
    run_blocking_app(|| Ok(crate::platforms::codebuddy::accounts::ide::status())).await
}

/// 读取本机 CodeBuddy IDE 当前登录并匹配账号库。
#[tauri::command]
pub async fn codebuddy_ide_detect() -> Result<Value, AppError> {
    run_blocking_app(|| Ok(crate::platforms::codebuddy::accounts::ide::detect_current_accounts())).await
}

/// 切换 CodeBuddy IDE 账号（按账号档位选择国内版 / 国际版客户端）。
#[tauri::command]
pub async fn codebuddy_ide_switch(uid: String, restart: Option<bool>) -> Result<Value, AppError> {
    let restart = restart.unwrap_or(false);
    run_blocking_app(move || crate::platforms::codebuddy::accounts::ide::switch_account(&uid, restart)).await
}

/// CodeBuddy CLI 配置与当前账号状态（脱敏，不返回 token）。
#[tauri::command]
pub async fn codebuddy_cli_status() -> Result<Value, AppError> {
    run_blocking_app(|| Ok(crate::platforms::codebuddy::accounts::cli::status())).await
}

/// 读取本机 CodeBuddy CLI 当前认证并匹配账号库。
#[tauri::command]
pub async fn codebuddy_cli_detect() -> Result<Value, AppError> {
    run_blocking_app(|| Ok(crate::platforms::codebuddy::accounts::cli::detect_current_account())).await
}

/// 切换 CodeBuddy CLI 默认账号（写 ~/.codebuddy/settings.json 与档位缓存）。
#[tauri::command]
pub async fn codebuddy_cli_switch(uid: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::codebuddy::accounts::cli::switch_account(&uid)).await
}

/// VS Code CodeBuddy 插件安装、运行、登录状态。
#[tauri::command]
pub async fn vscode_ext_status() -> Result<Value, AppError> {
    run_blocking_app(|| Ok(crate::platforms::codebuddy::accounts::vscode_ext::status())).await
}

/// 读取本机 VS Code CodeBuddy 插件当前登录并匹配账号库。
#[tauri::command]
pub async fn vscode_ext_detect() -> Result<Value, AppError> {
    run_blocking_app(crate::platforms::codebuddy::accounts::vscode_ext::detect_current_account).await
}

/// 切换 VS Code CodeBuddy 插件账号（运行中需勾选关闭并重启）。
#[tauri::command]
pub async fn vscode_ext_switch(uid: String, restart: Option<bool>) -> Result<Value, AppError> {
    let restart = restart.unwrap_or(false);
    run_blocking_app(move || crate::platforms::codebuddy::accounts::vscode_ext::switch_account(&uid, restart)).await
}

// ---------------------------------------------------------------------------
// 其它工具平台会话（只读）：VS Code 插件 / CodeBuddy IDE / CodeBuddy CLI
// ---------------------------------------------------------------------------

/// 列出某个工具平台的本地会话（只读，按最近消息时间倒序）。
#[tauri::command]
pub async fn tool_sessions_list(
    source: String,
    query: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
    dirs: Option<Vec<String>>,
) -> Result<Value, AppError> {
    run_blocking_app(move || {
        crate::platforms::codebuddy::session_service::list_query(
            &source,
            query.as_deref(),
            limit.map(|n| n as usize),
            offset.map(|n| n as usize),
            dirs.as_deref(),
        )
    })
    .await
}

/// 只读查看某个工具平台会话的对话内容（默认最新一页，`before` 向前翻页）。
#[tauri::command]
pub async fn tool_session_transcript(
    source: String,
    id: String,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::codebuddy::session_service::transcript(&source, &id, before, limit)).await
}

/// 修改扩展会话（重命名 / 置顶）。
#[tauri::command]
pub async fn tool_session_update(source: String, id: String, patch: Value) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::codebuddy::session_service::update(&source, &id, &patch)).await
}

/// 删除扩展会话：软删进入回收站，或彻底删除（先备份数据库）。
#[tauri::command]
pub async fn tool_sessions_delete(
    source: String,
    ids: Vec<String>,
    hard: Option<bool>,
) -> Result<Value, AppError> {
    let hard = hard.unwrap_or(false);
    run_blocking_app(move || crate::platforms::codebuddy::session_service::delete(&source, &ids, hard)).await
}

/// 从回收站恢复扩展会话。
#[tauri::command]
pub async fn tool_sessions_restore(source: String, ids: Vec<String>) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::codebuddy::session_service::restore(&source, &ids)).await
}

/// 把旧版扩展历史会话批量迁移到插件 5.1（catalog）存储：
/// 正文转 `~/.codebuddy/projects/<cwd>/<cid>.jsonl` + 补 `codebuddy.db` 目录记录，
/// 迁完备份并彻底删除旧 `history` 副本。
#[tauri::command]
pub async fn tool_sessions_migrate_to_v51(source: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::codebuddy::session_service::migrate_to_v51(&source)).await
}

/// 工具平台会话去重预览（只读扫描正文指纹，不改写平台数据）。
#[tauri::command]
pub async fn tool_sessions_dedup_preview(
    source: String,
    uid: Option<String>,
) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::dedup::tool_preview(&source, uid.as_deref())).await
}

/// 工具平台会话去重执行：每组保留最新活跃一份，其余移入回收站（各平台软删前各自备份）。
#[tauri::command]
pub async fn tool_sessions_dedup_run(source: String, uid: Option<String>) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::sessions::dedup::tool_run(&source, uid.as_deref())).await
}

/// 迁移会话的工作目录（真写平台原始数据：搬正文目录、改索引、改写数据库工作区列）。
#[tauri::command]
pub async fn tool_session_migrate_workspace(
    source: String,
    id: String,
    workspace: String,
) -> Result<Value, AppError> {
    run_blocking_app(move || crate::platforms::codebuddy::session_service::migrate_workspace(&source, &id, &workspace)).await
}

/// 迁移前探测目标工作目录是否合法（存在、是目录、绝对路径）。
#[tauri::command]
pub fn tool_session_probe_workspace(path: String) -> Value {
    crate::platforms::codebuddy::session_service::probe_workspace(&path)
}

// ---------------------------------------------------------------------------
