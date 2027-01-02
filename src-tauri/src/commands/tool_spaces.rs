use super::*;

/// 列出某平台的空间（含实时聚合的「未归入目录」虚拟分组与回收站）。
#[tauri::command]
pub async fn tool_spaces_list(platform: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::spaces::tool_spaces::list(&platform)).await
}

/// 新建空间（可含 0..n 个工作目录）。
#[tauri::command]
pub async fn tool_space_create(
    platform: String,
    name: String,
    folders: Vec<String>,
) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::spaces::tool_spaces::create(&platform, &name, folders)).await
}

/// 修改空间（重命名 / 调整目录 / 置顶）。
#[tauri::command]
pub async fn tool_space_update(
    platform: String,
    space_id: String,
    name: Option<String>,
    folders: Option<Vec<String>>,
    pinned: Option<bool>,
) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::spaces::tool_spaces::update(&platform, &space_id, name, folders, pinned)).await
}

/// 软删除空间（`restore = true` 时恢复）。
#[tauri::command]
pub async fn tool_space_delete(
    platform: String,
    space_id: String,
    restore: Option<bool>,
) -> Result<Value, AppError> {
    let restore = restore.unwrap_or(false);
    run_blocking_app(move || crate::application::spaces::tool_spaces::delete(&platform, &space_id, restore)).await
}

/// 彻底删除空间（先备份状态文件）。
#[tauri::command]
pub async fn tool_space_purge(platform: String, space_id: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::spaces::tool_spaces::purge(&platform, &space_id)).await
}

/// 合并同名且目录重叠的空间。
#[tauri::command]
pub async fn tool_spaces_merge_duplicates(platform: String) -> Result<Value, AppError> {
    run_blocking_app(move || crate::application::spaces::tool_spaces::merge_duplicates(&platform)).await
}

/// 探测目录是否存在 / 是否为空（添加目录时校验）。
#[tauri::command]
pub fn tool_space_probe(path: String) -> Value {
    crate::application::spaces::tool_spaces::probe_dir(&path)
}

// ---------------------------------------------------------------------------
