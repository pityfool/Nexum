use super::*;
use crate::domain::error::AppError;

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
) -> Result<Value, AppError> {
    sessions::list(
        &variant,
        &uid,
        query,
        space,
        group,
        source,
        include_deleted.unwrap_or(false),
        limit,
    ).map_err(AppError::from)
}

/// 只读查看某个会话的对话内容（本地正文 jsonl），从最新消息开始分页返回。
#[tauri::command]
pub fn session_transcript(
    variant: String,
    id: String,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, AppError> {
    sessions::transcript(&variant, &id, before, limit).map_err(AppError::from)
}

/// 更新单条会话：标题（自定义）/ 置顶 / 归属空间 / 任务分组。
#[tauri::command]
pub fn session_update(variant: String, session_id: String, patch: Value) -> Result<Value, AppError> {
    sessions::update(&variant, &session_id, patch).map_err(AppError::from)
}

/// 删除会话：`hard = false` 软删除（可恢复），`hard = true` 彻底删除（先备份整库）。
#[tauri::command]
pub fn sessions_delete(variant: String, ids: Vec<String>, hard: Option<bool>) -> Result<Value, AppError> {
    sessions::delete(&variant, ids, hard.unwrap_or(false)).map_err(AppError::from)
}

/// 从回收站恢复会话。
#[tauri::command]
pub fn sessions_restore(variant: String, ids: Vec<String>) -> Result<Value, AppError> {
    sessions::restore(&variant, ids).map_err(AppError::from)
}

/// 批量把会话分配到空间（`space_id = null` 表示移出空间）。
#[tauri::command]
pub fn sessions_assign_space(
    variant: String,
    ids: Vec<String>,
    space_id: Option<String>,
) -> Result<Value, AppError> {
    sessions::assign_space(&variant, ids, space_id).map_err(AppError::from)
}

/// 批量把会话加入任务分组（`group_id = null` 表示移出分组）。
#[tauri::command]
pub fn sessions_assign_group(
    variant: String,
    ids: Vec<String>,
    group_id: Option<String>,
) -> Result<Value, AppError> {
    sessions::assign_group(&variant, ids, group_id).map_err(AppError::from)
}

/// 会话去重预检：按正文指纹扫描重复副本，列出要保留 / 隐藏的会话（不写库）。
#[tauri::command]
pub fn sessions_dedup_preview(variant: String, uid: String) -> Result<Value, AppError> {
    sessions::dedup_preview(&variant, &uid).map_err(AppError::from)
}

/// 会话去重执行：每组只保留最新活跃的一份，其余副本移入回收站（可恢复），执行前自动备份。
#[tauri::command]
pub fn sessions_dedup_run(variant: String, uid: String) -> Result<Value, AppError> {
    sessions::dedup_run(&variant, &uid).map_err(AppError::from)
}

// ---------------------------------------------------------------------------
// 空间管理
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn spaces_list(variant: String, uid: String) -> Result<Value, AppError> {
    spaces::list(&variant, &uid).map_err(AppError::from)
}

#[tauri::command]
pub fn space_create(
    variant: String,
    uid: String,
    name: String,
    folders: Vec<String>,
) -> Result<Value, AppError> {
    spaces::create(&variant, &uid, &name, &folders).map_err(AppError::from)
}

#[tauri::command]
pub fn space_update(
    variant: String,
    space_id: String,
    name: Option<String>,
    folders: Option<Vec<String>>,
    pinned: Option<bool>,
) -> Result<Value, AppError> {
    spaces::update(&variant, &space_id, name, folders, pinned).map_err(AppError::from)
}

/// 软删除空间（`restore = false`，会话变为未分组）或恢复已删除空间（`restore = true`）。
#[tauri::command]
pub fn space_delete(variant: String, space_id: String, restore: Option<bool>) -> Result<Value, AppError> {
    spaces::delete(&variant, &space_id, restore.unwrap_or(false)).map_err(AppError::from)
}

#[tauri::command]
pub fn space_restore(variant: String, space_id: String) -> Result<Value, AppError> {
    spaces::delete(&variant, &space_id, true).map_err(AppError::from)
}

/// 彻底删除空间（不可恢复，删除前自动备份整库）。
#[tauri::command]
pub fn space_purge(variant: String, space_id: String) -> Result<Value, AppError> {
    spaces::purge(&variant, &space_id).map_err(AppError::from)
}

/// 合并某账号下重复的空间分组（同名同目录，或一方未填目录）。
#[tauri::command]
pub fn spaces_merge_duplicates(variant: String, uid: String) -> Result<Value, AppError> {
    spaces::merge_duplicates(&variant, &uid).map_err(AppError::from)
}

// ---------------------------------------------------------------------------
// 任务管理（任务分组：sessions.group_id / group_title）
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn task_groups_list(variant: String, uid: String) -> Result<Value, AppError> {
    spaces::task_groups_list(&variant, &uid).map_err(AppError::from)
}

#[tauri::command]
pub fn task_group_create(
    variant: String,
    uid: String,
    title: String,
    session_ids: Vec<String>,
) -> Result<Value, AppError> {
    spaces::task_group_create(&variant, &uid, &title, &session_ids).map_err(AppError::from)
}

#[tauri::command]
pub fn task_group_update(
    variant: String,
    group_id: String,
    title: Option<String>,
    add_ids: Option<Vec<String>>,
    remove_ids: Option<Vec<String>>,
) -> Result<Value, AppError> {
    spaces::task_group_update(&variant, &group_id, title, add_ids, remove_ids).map_err(AppError::from)
}

#[tauri::command]
pub fn task_group_delete(variant: String, group_id: String) -> Result<Value, AppError> {
    spaces::task_group_delete(&variant, &group_id).map_err(AppError::from)
}

// ---------------------------------------------------------------------------
