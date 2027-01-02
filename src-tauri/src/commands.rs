//! Tauri 命令层：账号库管理 + 迁移预检/执行 + 会话/空间/任务分组管理。

use serde::Deserialize;
use serde_json::{json, Value};

use crate::{accounts, migrate, opener, paths, sessions, settings, spaces, switch, updates};

/// OAuth 登录发起（返回 loginId 与浏览器授权链接）。
#[tauri::command]
pub async fn oauth_start(variant: String) -> Result<Value, String> {
    crate::oauth::oauth_start(variant).await
}

/// OAuth 轮询（等待扫码/授权完成，完成后自动入库）。
#[tauri::command]
pub async fn oauth_poll(login_id: String) -> Value {
    crate::oauth::oauth_poll(login_id).await
}

/// 全平台 OAuth 2.0 配置清单（内置公开配置 + 用户覆盖）。
#[tauri::command]
pub fn oauth2_configs() -> Value {
    crate::oauth2::configs_payload()
}

/// 更新某平台的 OAuth 2.0 配置。
#[tauri::command]
pub fn oauth2_update_config(platform: String, patch: Value) -> Result<Value, String> {
    crate::oauth2::update_config(&platform, &patch, false)
}

/// 恢复某平台的内置 OAuth 2.0 配置。
#[tauri::command]
pub fn oauth2_reset_config(platform: String) -> Result<Value, String> {
    crate::oauth2::update_config(&platform, &json!({}), true)
}

/// 发起标准 OAuth 2.0 授权码 + PKCE 登录（返回 authorizationUri）。
#[tauri::command]
pub async fn oauth2_start(platform: String) -> Result<Value, String> {
    crate::oauth2::oauth2_start(platform).await
}

/// 轮询 OAuth 2.0 回调状态并完成令牌交换与凭据写回。
#[tauri::command]
pub async fn oauth2_poll(login_id: String) -> Value {
    crate::oauth2::oauth2_poll(login_id).await
}

/// 取消进行中的 OAuth 2.0 授权。
#[tauri::command]
pub fn oauth2_cancel(login_id: String) -> Value {
    crate::oauth2::oauth2_cancel(&login_id)
}

/// 使用 refresh_token 刷新 OAuth 2.0 令牌并写回平台凭据。
#[tauri::command]
pub async fn oauth2_refresh(platform: String, uid: String) -> Result<Value, String> {
    crate::oauth2::oauth2_refresh(&platform, &uid).await
}

/// 设置与数据目录概况。
#[tauri::command]
pub fn get_settings() -> Value {
    settings::payload()
}

/// 局部更新设置（主题 / 启动检查更新 / 代理）。
#[tauri::command]
pub fn update_settings(patch: Value) -> Result<Value, String> {
    settings::update(&patch)?;
    Ok(settings::payload())
}

/// 检查应用更新（GitHub Releases）。
#[tauri::command]
pub async fn check_update() -> Value {
    updates::check().await
}

/// 用系统浏览器打开链接。
#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    opener::open_url(&url)
}

/// 打开应用数据目录（root）或备份目录（backups）。
#[tauri::command]
pub fn open_app_dir(target: Option<String>) -> Result<(), String> {
    let dir = match target.as_deref() {
        Some("backups") => settings::backups_dir(),
        _ => accounts::store_dir(),
    };
    let _ = std::fs::create_dir_all(&dir);
    opener::open_dir(&dir)
}

/// 打开某次迁移的备份目录（只允许备份根目录下的路径）。
#[tauri::command]
pub fn open_backup_path(path: String) -> Result<(), String> {
    let root = settings::backups_dir();
    let p = std::path::PathBuf::from(path.trim());
    if !p.starts_with(&root) {
        return Err("只允许打开备份目录内的路径".to_string());
    }
    if !p.exists() {
        return Err("该备份目录不存在（可能已被清理）".to_string());
    }
    opener::open_dir(&p)
}

/// 可用平台列表（含能力矩阵与状态），供前端侧边栏渲染。
#[tauri::command]
pub fn platforms_list() -> Value {
    crate::application::platform_catalog::platforms_payload()
}

#[tauri::command]
pub fn list_accounts() -> Value {
    accounts::list_payload()
}

#[tauri::command]
pub fn add_account(uid: String, name: String, variant: String, note: String) -> Result<Value, String> {
    accounts::add(&uid, &name, &variant, &note)
}

/// 捕获当前登录账号（含凭据，可切换）。
#[tauri::command]
pub fn capture_current_account(variant: String) -> Result<Value, String> {
    accounts::capture_current(&variant)
}

#[tauri::command]
pub fn update_account(
    uid: String,
    name: Option<String>,
    note: Option<String>,
    variant: Option<String>,
) -> Result<Value, String> {
    accounts::update(&uid, name, note, variant)
}

#[tauri::command]
pub fn remove_account(uid: String) -> Result<Value, String> {
    accounts::remove(&uid)
}

/// 从账号文件（.json）导入账号，按 uid 去重合并。
#[tauri::command]
pub fn import_accounts(path: String) -> Result<Value, String> {
    let (payload, imported, skipped) = accounts::import_from_path(&path)?;
    Ok(serde_json::json!({ "payload": payload, "imported": imported, "skipped": skipped }))
}

/// 导出账号库到指定路径。
#[tauri::command]
pub fn export_accounts(path: String) -> Result<usize, String> {
    accounts::export_to_path(&path)
}

#[tauri::command]
pub fn detect_current() -> Value {
    let cn = crate::auth::current_uid(paths::Variant::Cn);
    let ai = crate::auth::current_uid(paths::Variant::Ai);
    serde_json::json!({ "cn": cn, "ai": ai })
}

#[tauri::command]
pub fn preview_migration(target_uid: String, variant: String) -> Result<Value, String> {
    migrate::preview(&target_uid, &variant)
}

#[tauri::command]
pub fn run_migration(target_uid: String, variant: String, confirm_uid: String) -> Result<Value, String> {
    migrate::run(&target_uid, &variant, &confirm_uid)
}

/// 合并范围预览：目标账号 + 本机所有其它账号（切换确认弹窗展示将并入的账号与数据量）。
#[tauri::command]
pub fn merge_preview(variant: String, target_uid: String) -> Result<Value, String> {
    migrate::scope_payload(&variant, &target_uid)
}

/// 切换登录到目标账号并重启 WorkBuddy。
/// `merge` 默认 `true`：先把本机所有账号的本地会话 / 空间合并到目标账号；`false` 时只换登录态。
#[tauri::command]
pub fn switch_account(
    target_uid: String,
    variant: String,
    merge: Option<bool>,
) -> Result<Value, String> {
    switch::switch(&target_uid, &variant, merge)
}

/// 一键切换并迁移：合并本机所有账号的数据到目标账号 + 去重，再切到目标账号登录并重启。
#[tauri::command]
pub fn migrate_and_switch(
    target_uid: String,
    variant: String,
    confirm_uid: String,
) -> Result<Value, String> {
    switch::migrate_and_switch(&target_uid, &variant, &confirm_uid)
}

/// 某账号在本机数据库里的本地会话 / 空间数量（切换前提示用）。
#[tauri::command]
pub fn account_data_stats(variant: String, uid: String) -> Value {
    crate::db::account_data_counts(paths::Variant::from_str(&variant), &uid)
}

/// 探测目录状态（是否存在 / 是否目录 / 是否为空目录），用于空间编辑移除目录前的提示。
#[tauri::command]
pub fn space_folder_probe(path: String) -> Value {
    spaces::folder_probe(&path)
}

/// 删除空目录（非空 / 符号链接 / 盘根等一律拒绝）。
#[tauri::command]
pub fn space_folder_delete_empty(path: String) -> Result<Value, String> {
    spaces::delete_empty_folder(&path)
}

/// 移除空间的单个项目目录：只删点中的这一条关联（可选同时删除空目录），其余目录保留。
#[tauri::command]
pub fn space_folder_remove(
    variant: String,
    space_id: String,
    path: String,
    delete_dir: Option<bool>,
) -> Result<Value, String> {
    spaces::remove_folder(&variant, &space_id, &path, delete_dir.unwrap_or(false))
}

/// 系统信息：数据根是否存在、是否有登录态，用于前端首屏提示。
#[tauri::command]
pub fn system_status() -> Value {
    let cn_root = paths::Variant::Cn.data_root();
    let ai_root = paths::Variant::Ai.data_root();
    let cn = crate::auth::current_uid(paths::Variant::Cn);
    let ai = crate::auth::current_uid(paths::Variant::Ai);
    serde_json::json!({
        "cn": {
            "dataRoot": cn_root.to_string_lossy(),
            "hasDb": cn_root.join("workbuddy.db").is_file(),
            "currentUid": cn,
        },
        "ai": {
            "dataRoot": ai_root.to_string_lossy(),
            "hasDb": ai_root.join("workbuddy.db").is_file(),
            "currentUid": ai,
        },
        "accountsFile": accounts::accounts_file().to_string_lossy(),
    })
}

// ---------------------------------------------------------------------------
// 会话管理（WorkBuddy 会话表的 CRUD）
// ---------------------------------------------------------------------------

/// 列出某账号的会话（搜索 / 空间 / 任务分组 / 回收站过滤）。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn sessions_list(
    variant: String,
    uid: String,
    query: Option<String>,
    space: Option<String>,
    group: Option<String>,
    source: Option<String>,
    include_deleted: Option<bool>,
    limit: Option<usize>,
) -> Result<Value, String> {
    sessions::list(
        &variant,
        &uid,
        query,
        space,
        group,
        source,
        include_deleted.unwrap_or(false),
        limit,
    )
}

/// 只读查看某个会话的对话内容（本地正文 jsonl），从最新消息开始分页返回。
#[tauri::command]
pub fn session_transcript(
    variant: String,
    id: String,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    sessions::transcript(&variant, &id, before, limit)
}

/// 更新单条会话：标题（自定义）/ 置顶 / 归属空间 / 任务分组。
#[tauri::command]
pub fn session_update(variant: String, session_id: String, patch: Value) -> Result<Value, String> {
    sessions::update(&variant, &session_id, patch)
}

/// 删除会话：`hard = false` 软删除（可恢复），`hard = true` 彻底删除（先备份整库）。
#[tauri::command]
pub fn sessions_delete(variant: String, ids: Vec<String>, hard: Option<bool>) -> Result<Value, String> {
    sessions::delete(&variant, ids, hard.unwrap_or(false))
}

/// 从回收站恢复会话。
#[tauri::command]
pub fn sessions_restore(variant: String, ids: Vec<String>) -> Result<Value, String> {
    sessions::restore(&variant, ids)
}

/// 批量把会话分配到空间（`space_id = null` 表示移出空间）。
#[tauri::command]
pub fn sessions_assign_space(
    variant: String,
    ids: Vec<String>,
    space_id: Option<String>,
) -> Result<Value, String> {
    sessions::assign_space(&variant, ids, space_id)
}

/// 批量把会话加入任务分组（`group_id = null` 表示移出分组）。
#[tauri::command]
pub fn sessions_assign_group(
    variant: String,
    ids: Vec<String>,
    group_id: Option<String>,
) -> Result<Value, String> {
    sessions::assign_group(&variant, ids, group_id)
}

/// 会话去重预检：按正文指纹扫描重复副本，列出要保留 / 隐藏的会话（不写库）。
#[tauri::command]
pub fn sessions_dedup_preview(variant: String, uid: String) -> Result<Value, String> {
    sessions::dedup_preview(&variant, &uid)
}

/// 会话去重执行：每组只保留最新活跃的一份，其余副本移入回收站（可恢复），执行前自动备份。
#[tauri::command]
pub fn sessions_dedup_run(variant: String, uid: String) -> Result<Value, String> {
    sessions::dedup_run(&variant, &uid)
}

// ---------------------------------------------------------------------------
// 空间管理
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn spaces_list(variant: String, uid: String) -> Result<Value, String> {
    spaces::list(&variant, &uid)
}

#[tauri::command]
pub fn space_create(
    variant: String,
    uid: String,
    name: String,
    folders: Vec<String>,
) -> Result<Value, String> {
    spaces::create(&variant, &uid, &name, &folders)
}

#[tauri::command]
pub fn space_update(
    variant: String,
    space_id: String,
    name: Option<String>,
    folders: Option<Vec<String>>,
    pinned: Option<bool>,
) -> Result<Value, String> {
    spaces::update(&variant, &space_id, name, folders, pinned)
}

/// 软删除空间（`restore = false`，会话变为未分组）或恢复已删除空间（`restore = true`）。
#[tauri::command]
pub fn space_delete(variant: String, space_id: String, restore: Option<bool>) -> Result<Value, String> {
    spaces::delete(&variant, &space_id, restore.unwrap_or(false))
}

#[tauri::command]
pub fn space_restore(variant: String, space_id: String) -> Result<Value, String> {
    spaces::delete(&variant, &space_id, true)
}

/// 彻底删除空间（不可恢复，删除前自动备份整库）。
#[tauri::command]
pub fn space_purge(variant: String, space_id: String) -> Result<Value, String> {
    spaces::purge(&variant, &space_id)
}

/// 合并某账号下重复的空间分组（同名同目录，或一方未填目录）。
#[tauri::command]
pub fn spaces_merge_duplicates(variant: String, uid: String) -> Result<Value, String> {
    spaces::merge_duplicates(&variant, &uid)
}

// ---------------------------------------------------------------------------
// 任务管理（任务分组：sessions.group_id / group_title）
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn task_groups_list(variant: String, uid: String) -> Result<Value, String> {
    spaces::task_groups_list(&variant, &uid)
}

#[tauri::command]
pub fn task_group_create(
    variant: String,
    uid: String,
    title: String,
    session_ids: Vec<String>,
) -> Result<Value, String> {
    spaces::task_group_create(&variant, &uid, &title, &session_ids)
}

#[tauri::command]
pub fn task_group_update(
    variant: String,
    group_id: String,
    title: Option<String>,
    add_ids: Option<Vec<String>>,
    remove_ids: Option<Vec<String>>,
) -> Result<Value, String> {
    spaces::task_group_update(&variant, &group_id, title, add_ids, remove_ids)
}

#[tauri::command]
pub fn task_group_delete(variant: String, group_id: String) -> Result<Value, String> {
    spaces::task_group_delete(&variant, &group_id)
}

// ---------------------------------------------------------------------------
// 其它工具平台：CodeBuddy IDE / CodeBuddy CLI / VS Code CodeBuddy 插件
// ---------------------------------------------------------------------------

/// 把可能阻塞的工作（进程枚举 / 注册表扫描 / 等待客户端退出）放到阻塞线程池执行，
/// 不占用 Tauri 主线程与异步运行时线程，界面在读取状态、切换账号时保持流畅。
async fn run_blocking<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("后台任务执行失败: {e}"))?
}

/// CodeBuddy IDE（国内版 / 国际版）安装、运行、登录状态。
#[tauri::command]
pub async fn codebuddy_ide_status() -> Result<Value, String> {
    run_blocking(|| Ok(crate::codebuddy_ide::status())).await
}

/// 读取本机 CodeBuddy IDE 当前登录并匹配账号库。
#[tauri::command]
pub async fn codebuddy_ide_detect() -> Result<Value, String> {
    run_blocking(|| Ok(crate::codebuddy_ide::detect_current_accounts())).await
}

/// 切换 CodeBuddy IDE 账号（按账号档位选择国内版 / 国际版客户端）。
#[tauri::command]
pub async fn codebuddy_ide_switch(uid: String, restart: Option<bool>) -> Result<Value, String> {
    let restart = restart.unwrap_or(false);
    run_blocking(move || crate::codebuddy_ide::switch_account(&uid, restart)).await
}

/// CodeBuddy CLI 配置与当前账号状态（脱敏，不返回 token）。
#[tauri::command]
pub async fn codebuddy_cli_status() -> Result<Value, String> {
    run_blocking(|| Ok(crate::codebuddy_cli::status())).await
}

/// 读取本机 CodeBuddy CLI 当前认证并匹配账号库。
#[tauri::command]
pub async fn codebuddy_cli_detect() -> Result<Value, String> {
    run_blocking(|| Ok(crate::codebuddy_cli::detect_current_account())).await
}

/// 切换 CodeBuddy CLI 默认账号（写 ~/.codebuddy/settings.json 与档位缓存）。
#[tauri::command]
pub async fn codebuddy_cli_switch(uid: String) -> Result<Value, String> {
    run_blocking(move || crate::codebuddy_cli::switch_account(&uid)).await
}

/// VS Code CodeBuddy 插件安装、运行、登录状态。
#[tauri::command]
pub async fn vscode_ext_status() -> Result<Value, String> {
    run_blocking(|| Ok(crate::vscode_ext::status())).await
}

/// 读取本机 VS Code CodeBuddy 插件当前登录并匹配账号库。
#[tauri::command]
pub async fn vscode_ext_detect() -> Result<Value, String> {
    run_blocking(crate::vscode_ext::detect_current_account).await
}

/// 切换 VS Code CodeBuddy 插件账号（运行中需勾选关闭并重启）。
#[tauri::command]
pub async fn vscode_ext_switch(uid: String, restart: Option<bool>) -> Result<Value, String> {
    let restart = restart.unwrap_or(false);
    run_blocking(move || crate::vscode_ext::switch_account(&uid, restart)).await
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
) -> Result<Value, String> {
    run_blocking(move || {
        crate::tool_sessions::list_query(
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
) -> Result<Value, String> {
    run_blocking(move || crate::tool_sessions::transcript(&source, &id, before, limit)).await
}

/// 修改扩展会话（重命名 / 置顶）。
#[tauri::command]
pub async fn tool_session_update(source: String, id: String, patch: Value) -> Result<Value, String> {
    run_blocking(move || crate::tool_sessions::update(&source, &id, &patch)).await
}

/// 删除扩展会话：软删进入回收站，或彻底删除（先备份数据库）。
#[tauri::command]
pub async fn tool_sessions_delete(
    source: String,
    ids: Vec<String>,
    hard: Option<bool>,
) -> Result<Value, String> {
    let hard = hard.unwrap_or(false);
    run_blocking(move || crate::tool_sessions::delete(&source, &ids, hard)).await
}

/// 从回收站恢复扩展会话。
#[tauri::command]
pub async fn tool_sessions_restore(source: String, ids: Vec<String>) -> Result<Value, String> {
    run_blocking(move || crate::tool_sessions::restore(&source, &ids)).await
}

/// 把旧版扩展历史会话批量迁移到插件 5.1（catalog）存储：
/// 正文转 `~/.codebuddy/projects/<cwd>/<cid>.jsonl` + 补 `codebuddy.db` 目录记录，
/// 迁完备份并彻底删除旧 `history` 副本。
#[tauri::command]
pub async fn tool_sessions_migrate_to_v51(source: String) -> Result<Value, String> {
    run_blocking(move || crate::tool_sessions::migrate_to_v51(&source)).await
}

/// 工具平台会话去重预览（只读扫描正文指纹，不改写平台数据）。
#[tauri::command]
pub async fn tool_sessions_dedup_preview(
    source: String,
    uid: Option<String>,
) -> Result<Value, String> {
    run_blocking(move || crate::session_dedup::tool_preview(&source, uid.as_deref())).await
}

/// 工具平台会话去重执行：每组保留最新活跃一份，其余移入回收站（各平台软删前各自备份）。
#[tauri::command]
pub async fn tool_sessions_dedup_run(source: String, uid: Option<String>) -> Result<Value, String> {
    run_blocking(move || crate::session_dedup::tool_run(&source, uid.as_deref())).await
}

/// 迁移会话的工作目录（真写平台原始数据：搬正文目录、改索引、改写数据库工作区列）。
#[tauri::command]
pub async fn tool_session_migrate_workspace(
    source: String,
    id: String,
    workspace: String,
) -> Result<Value, String> {
    run_blocking(move || crate::tool_sessions::migrate_workspace(&source, &id, &workspace)).await
}

/// 迁移前探测目标工作目录是否合法（存在、是目录、绝对路径）。
#[tauri::command]
pub fn tool_session_probe_workspace(path: String) -> Value {
    crate::tool_sessions::probe_workspace(&path)
}

// ---------------------------------------------------------------------------
// 通用 AI 工具会话资产：Claude Code / Codex / Gemini CLI / Copilot CLI / Qoder CLI
// ---------------------------------------------------------------------------

/// 列出某个应用（AI 工具）的会话（正常 + 回收站）；`tool` 为空时列出全部工具。
#[tauri::command]
pub async fn agent_sessions_list(tool: Option<String>, dirs: Option<Vec<String>>) -> Result<Value, String> {
    run_blocking(move || crate::agent_sessions::list_for_dirs(tool.as_deref(), dirs.as_deref())).await
}

/// 读取某条会话的正文（游标分页：默认最新一页，`before` 向前翻页）。
#[tauri::command]
pub async fn agent_session_transcript(
    tool: String,
    sid: String,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    run_blocking(move || crate::agent_sessions::transcript(&tool, &sid, before, limit)).await
}

/// 修改会话资产（自定义标题 / 置顶）。
#[tauri::command]
pub async fn agent_session_update(tool: String, sid: String, patch: Value) -> Result<Value, String> {
    run_blocking(move || crate::agent_sessions::update(&tool, &sid, &patch)).await
}

/// 修改会话标题：有原生标题字段的工具写回其原始会话存储（先备份），其余落本地覆盖层。
#[tauri::command]
pub async fn agent_session_set_title(tool: String, sid: String, title: String) -> Result<Value, String> {
    run_blocking(move || crate::agent_sessions::set_title(&tool, &sid, &title)).await
}

/// 修改会话的工作目录（= 所属空间）：真正改写该工具原始会话存储里的工作目录字段。
#[tauri::command]
pub async fn agent_session_set_workspace(
    tool: String,
    sid: String,
    workspace: String,
) -> Result<Value, String> {
    run_blocking(move || crate::agent_sessions::set_workspace(&tool, &sid, &workspace)).await
}

/// 删除会话资产：软删移入回收站，或彻底删除（先备份）。
#[tauri::command]
pub async fn agent_sessions_delete(ids: Vec<String>, hard: Option<bool>) -> Result<Value, String> {
    let hard = hard.unwrap_or(false);
    run_blocking(move || crate::agent_sessions::delete(&ids, hard)).await
}

/// 从回收站恢复会话资产。
#[tauri::command]
pub async fn agent_sessions_restore(ids: Vec<String>) -> Result<Value, String> {
    run_blocking(move || crate::agent_sessions::restore(&ids)).await
}

/// AI 工具会话去重预览（只读扫描正文指纹，不改写平台数据）。
#[tauri::command]
pub async fn agent_sessions_dedup_preview(tool: Option<String>) -> Result<Value, String> {
    run_blocking(move || crate::session_dedup::agent_preview(tool.as_deref())).await
}

/// AI 工具会话去重执行：每组保留最新活跃一份，其余移入回收站（各平台软删前各自备份）。
#[tauri::command]
pub async fn agent_sessions_dedup_run(tool: Option<String>) -> Result<Value, String> {
    run_blocking(move || crate::session_dedup::agent_run(tool.as_deref())).await
}

// ---------------------------------------------------------------------------
// 通用 AI 工具账号管理（16 个会话来源的账号档案捕获 / 切换 / 编辑 / 删除）
// ---------------------------------------------------------------------------

/// 列出某工具保存的账号档案、当前生效账号与账号相关文件清单。
#[tauri::command]
pub async fn agent_accounts_list(tool: String) -> Result<Value, String> {
    run_blocking(move || crate::tool_accounts::list(&tool)).await
}

/// 把本机当前登录 / 配置捕获为一份账号档案。
#[tauri::command]
pub async fn agent_account_capture(
    tool: String,
    name: String,
    note: String,
) -> Result<Value, String> {
    run_blocking(move || crate::tool_accounts::capture(&tool, &name, &note)).await
}

/// 切换到指定账号档案：先备份本机当前文件，再整体写回目标档案。
#[tauri::command]
pub async fn agent_account_switch(tool: String, id: String) -> Result<Value, String> {
    run_blocking(move || crate::tool_accounts::switch(&tool, &id)).await
}

/// 修改账号名称 / 备注。
#[tauri::command]
pub async fn agent_account_update(
    tool: String,
    id: String,
    name: Option<String>,
    note: Option<String>,
) -> Result<Value, String> {
    run_blocking(move || {
        crate::tool_accounts::update(&tool, &id, name.as_deref(), note.as_deref())
    })
    .await
}

/// 用本机当前登录 / 配置更新指定账号档案的快照。
#[tauri::command]
pub async fn agent_account_recapture(tool: String, id: String) -> Result<Value, String> {
    run_blocking(move || crate::tool_accounts::recapture(&tool, &id)).await
}

/// 删除账号档案（只删 Nexum 保存的快照，不改动本机当前登录 / 配置）。
#[tauri::command]
pub async fn agent_account_remove(tool: String, id: String) -> Result<Value, String> {
    run_blocking(move || crate::tool_accounts::remove(&tool, &id)).await
}

/// 联网校验 AI 工具账号档案保存的凭据是否仍有效（只读 GET，仅访问平台官方接口）。
#[tauri::command]
pub async fn agent_account_probe(tool: String, id: String) -> Result<Value, String> {
    crate::credential_probe::probe_tool(&tool, &id).await
}

/// 联网校验 WorkBuddy 账号库中某账号的登录凭据是否仍有效（只读 GET，仅访问平台官方接口）。
#[tauri::command]
pub async fn account_probe(uid: String) -> Result<Value, String> {
    crate::credential_probe::probe_workbuddy(&uid).await
}

// ---------------------------------------------------------------------------
// 跨平台迁移（复制会话到其它平台的原始存储）
// ---------------------------------------------------------------------------

/// 跨平台迁移可用平台清单：来源（全部支持会话的平台）与能否作为接收方。
#[tauri::command]
pub async fn cross_migrate_targets() -> Result<Value, String> {
    run_blocking(|| Ok(crate::cross_migrate::targets_payload())).await
}

/// 列出某来源平台可迁移的会话（带上目标平台的「已迁移」标记）。
#[tauri::command]
pub async fn cross_migrate_sessions(
    source: String,
    variant: Option<String>,
    target: Option<String>,
) -> Result<Value, String> {
    run_blocking(move || {
        crate::cross_migrate::sessions_payload(&source, variant.as_deref(), target.as_deref())
    })
    .await
}

/// 执行跨平台迁移（迁移语义：写入成功的来源会话移入来源平台回收站）。
#[tauri::command]
pub async fn cross_migrate_run(
    source: String,
    target: String,
    ids: Vec<String>,
    source_variant: Option<String>,
    target_variant: Option<String>,
    with_groups: bool,
) -> Result<Value, String> {
    run_blocking(move || {
        crate::cross_migrate::run(crate::cross_migrate::RunInput {
            source,
            target,
            ids,
            source_variant,
            target_variant,
            with_groups,
        })
    })
    .await
}

// ---------------------------------------------------------------------------
// 工具 / AI Agent 平台空间管理（工作空间 = 一组工作目录）
// ---------------------------------------------------------------------------

/// 列出某平台的空间（含实时聚合的「未归入目录」虚拟分组与回收站）。
#[tauri::command]
pub async fn tool_spaces_list(platform: String) -> Result<Value, String> {
    run_blocking(move || crate::tool_spaces::list(&platform)).await
}

/// 新建空间（可含 0..n 个工作目录）。
#[tauri::command]
pub async fn tool_space_create(
    platform: String,
    name: String,
    folders: Vec<String>,
) -> Result<Value, String> {
    run_blocking(move || crate::tool_spaces::create(&platform, &name, folders)).await
}

/// 修改空间（重命名 / 调整目录 / 置顶）。
#[tauri::command]
pub async fn tool_space_update(
    platform: String,
    space_id: String,
    name: Option<String>,
    folders: Option<Vec<String>>,
    pinned: Option<bool>,
) -> Result<Value, String> {
    run_blocking(move || crate::tool_spaces::update(&platform, &space_id, name, folders, pinned)).await
}

/// 软删除空间（`restore = true` 时恢复）。
#[tauri::command]
pub async fn tool_space_delete(
    platform: String,
    space_id: String,
    restore: Option<bool>,
) -> Result<Value, String> {
    let restore = restore.unwrap_or(false);
    run_blocking(move || crate::tool_spaces::delete(&platform, &space_id, restore)).await
}

/// 彻底删除空间（先备份状态文件）。
#[tauri::command]
pub async fn tool_space_purge(platform: String, space_id: String) -> Result<Value, String> {
    run_blocking(move || crate::tool_spaces::purge(&platform, &space_id)).await
}

/// 合并同名且目录重叠的空间。
#[tauri::command]
pub async fn tool_spaces_merge_duplicates(platform: String) -> Result<Value, String> {
    run_blocking(move || crate::tool_spaces::merge_duplicates(&platform)).await
}

/// 探测目录是否存在 / 是否为空（添加目录时校验）。
#[tauri::command]
pub fn tool_space_probe(path: String) -> Value {
    crate::tool_spaces::probe_dir(&path)
}

// ---------------------------------------------------------------------------
// 自定义模型（上游中转站接入）：WorkBuddy / VS Code CodeBuddy 插件共用
// ---------------------------------------------------------------------------

/// 列出某平台原生模型配置（API Key 脱敏）。
#[tauri::command]
pub fn native_platform_models_list(platform: String) -> Result<Value, String> {
    crate::platform_models::list(&platform)
}

/// 新增 / 编辑某平台原生模型配置。
#[tauri::command]
pub fn native_platform_models_save(
    platform: String,
    model: Value,
    previous_id: Option<String>,
) -> Result<Value, String> {
    crate::platform_models::save(&platform, model, previous_id)
}

/// 批量删除某平台原生模型配置（一次备份、一次写入）。
#[tauri::command]
pub fn native_platform_models_batch_delete(
    platform: String,
    ids: Vec<String>,
) -> Result<Value, String> {
    crate::platform_models::batch_delete(&platform, ids)
}

/// 测试某平台原生模型的连通性（密钥仅在后端读取）。
#[tauri::command]
pub async fn native_platform_models_test(
    platform: String,
    model_id: String,
    url: String,
    api: String,
) -> Result<Value, String> {
    crate::platform_models::test_model(&platform, &model_id, &url, &api).await
}

/// 列出某个目标（`workbuddy-cn` / `workbuddy-ai` / `vscode-codebuddy`）的自定义模型（API Key 脱敏）。
#[tauri::command]
pub fn platform_models_list(target: String) -> Result<Value, String> {
    crate::workbuddy_models::list(&target)
}

/// 新增 / 更新一条自定义模型配置（`previousId` 存在表示编辑并允许改 id）。
#[tauri::command]
pub fn platform_models_save(
    target: String,
    model: Value,
    previous_id: Option<String>,
) -> Result<Value, String> {
    crate::workbuddy_models::save(&target, model, previous_id)
}

/// 删除一条自定义模型配置。
#[tauri::command]
pub fn platform_models_delete(target: String, id: String) -> Result<Value, String> {
    crate::workbuddy_models::delete(&target, &id)
}

/// 批量删除自定义模型配置（一次备份、一次写入）。
#[tauri::command]
pub fn platform_models_batch_delete(target: String, ids: Vec<String>) -> Result<Value, String> {
    crate::workbuddy_models::batch_delete(&target, ids)
}

/// 批量添加自定义模型（从上游拉取的模型列表里勾选的条目）。
#[tauri::command]
pub fn platform_models_batch_add(
    target: String,
    entries: Vec<Value>,
    template: Value,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    crate::workbuddy_models::batch_add(&target, entries, template, api_key_from)
}

/// 从上游中转站拉取可用模型列表（`GET <base>/models`）。
#[tauri::command]
pub async fn platform_models_fetch_upstream(
    target: String,
    url: String,
    api_key: Option<String>,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    crate::workbuddy_models::fetch_upstream(&target, &url, api_key, api_key_from).await
}

/// 测试模型连通性（Chat Completions 发极短对话；Responses 协议探测模型列表接口）。
#[tauri::command]
pub async fn platform_models_test(
    target: String,
    url: String,
    model_id: String,
    use_custom_protocol: bool,
    api: String,
    api_key: Option<String>,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    crate::workbuddy_models::test_model(
        &target,
        &url,
        &model_id,
        use_custom_protocol,
        &api,
        api_key,
        api_key_from,
    )
    .await
}

// ---------------------------------------------------------------------------
// 兼容旧命令：WorkBuddy 档位值（`cn` / `ai`）
// ---------------------------------------------------------------------------

/// 列出某档位的自定义模型（API Key 脱敏）。
#[tauri::command]
pub fn workbuddy_models_list(variant: String) -> Result<Value, String> {
    crate::workbuddy_models::list(&variant)
}

/// 新增 / 更新一条自定义模型配置（`previousId` 存在表示编辑并允许改 id）。
#[tauri::command]
pub fn workbuddy_models_save(
    variant: String,
    model: Value,
    previous_id: Option<String>,
) -> Result<Value, String> {
    crate::workbuddy_models::save(&variant, model, previous_id)
}

/// 删除一条自定义模型配置。
#[tauri::command]
pub fn workbuddy_models_delete(variant: String, id: String) -> Result<Value, String> {
    crate::workbuddy_models::delete(&variant, &id)
}

/// 批量添加自定义模型（从上游拉取的模型列表里勾选的条目）。
#[tauri::command]
pub fn workbuddy_models_batch_add(
    variant: String,
    entries: Vec<Value>,
    template: Value,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    crate::workbuddy_models::batch_add(&variant, entries, template, api_key_from)
}

/// 从上游中转站拉取可用模型列表（`GET <base>/models`）。
#[tauri::command]
pub async fn workbuddy_models_fetch_upstream(
    variant: String,
    url: String,
    api_key: Option<String>,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    crate::workbuddy_models::fetch_upstream(&variant, &url, api_key, api_key_from).await
}

/// 测试模型连通性（Chat Completions 发极短对话；Responses 协议探测模型列表接口）。
#[tauri::command]
pub async fn workbuddy_models_test(
    variant: String,
    url: String,
    model_id: String,
    use_custom_protocol: bool,
    api: String,
    api_key: Option<String>,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    crate::workbuddy_models::test_model(
        &variant,
        &url,
        &model_id,
        use_custom_protocol,
        &api,
        api_key,
        api_key_from,
    )
    .await
}

#[allow(dead_code)]
#[derive(Deserialize)]
pub struct _Unused;
