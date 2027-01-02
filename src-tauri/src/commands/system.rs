use super::*;
use crate::domain::error::AppError;

/// 设置与数据目录概况。
#[tauri::command]
pub fn get_settings() -> Value {
    settings::payload()
}

/// 局部更新设置（主题 / 启动检查更新 / 代理）。
#[tauri::command]
pub fn update_settings(patch: Value) -> Result<Value, AppError> {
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
pub fn open_url(url: String) -> Result<(), AppError> {
    opener::open_url(&url).map_err(AppError::from)
}

/// 打开应用数据目录（root）或备份目录（backups）。
#[tauri::command]
pub fn open_app_dir(target: Option<String>) -> Result<(), AppError> {
    let dir = match target.as_deref() {
        Some("backups") => settings::backups_dir(),
        _ => accounts::store_dir(),
    };
    let _ = std::fs::create_dir_all(&dir);
    opener::open_dir(&dir).map_err(AppError::from)
}

/// 打开某次迁移的备份目录（只允许备份根目录下的路径）。
#[tauri::command]
pub fn open_backup_path(path: String) -> Result<(), AppError> {
    let root = settings::backups_dir();
    let p = std::path::PathBuf::from(path.trim());
    if !p.starts_with(&root) {
        return Err(AppError::InvalidInput(
            "只允许打开备份目录内的路径".to_string(),
        ));
    }
    if !p.exists() {
        return Err(AppError::NotFound(
            "该备份目录不存在（可能已被清理）".to_string(),
        ));
    }
    opener::open_dir(&p).map_err(AppError::from)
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
pub fn add_account(uid: String, name: String, variant: String, note: String) -> Result<Value, AppError> {
    accounts::add(&uid, &name, &variant, &note).map_err(AppError::from)
}

/// 捕获当前登录账号（含凭据，可切换）。
#[tauri::command]
pub fn capture_current_account(variant: String) -> Result<Value, AppError> {
    accounts::capture_current(&variant).map_err(AppError::from)
}

#[tauri::command]
pub fn update_account(
    uid: String,
    name: Option<String>,
    note: Option<String>,
    variant: Option<String>,
) -> Result<Value, AppError> {
    accounts::update(&uid, name, note, variant).map_err(AppError::from)
}

#[tauri::command]
pub fn remove_account(uid: String) -> Result<Value, AppError> {
    accounts::remove(&uid).map_err(AppError::from)
}

/// 从账号文件（.json）导入账号，按 uid 去重合并。
#[tauri::command]
pub fn import_accounts(path: String) -> Result<Value, AppError> {
    let (payload, imported, skipped) = accounts::import_from_path(&path)?;
    Ok(serde_json::json!({ "payload": payload, "imported": imported, "skipped": skipped }))
}

/// 导出账号库到指定路径。
#[tauri::command]
pub fn export_accounts(path: String) -> Result<usize, AppError> {
    accounts::export_to_path(&path).map_err(AppError::from)
}

#[tauri::command]
pub fn detect_current() -> Value {
    let cn = crate::platforms::workbuddy::accounts::auth::current_uid(paths::Variant::Cn);
    let ai = crate::platforms::workbuddy::accounts::auth::current_uid(paths::Variant::Ai);
    serde_json::json!({ "cn": cn, "ai": ai })
}

#[tauri::command]
pub fn preview_migration(target_uid: String, variant: String) -> Result<Value, AppError> {
    migrate::preview(&target_uid, &variant).map_err(AppError::from)
}

#[tauri::command]
pub fn run_migration(target_uid: String, variant: String, confirm_uid: String) -> Result<Value, AppError> {
    migrate::run(&target_uid, &variant, &confirm_uid).map_err(AppError::from)
}

/// 合并范围预览：目标账号 + 本机所有其它账号（切换确认弹窗展示将并入的账号与数据量）。
#[tauri::command]
pub fn merge_preview(variant: String, target_uid: String) -> Result<Value, AppError> {
    migrate::scope_payload(&variant, &target_uid).map_err(AppError::from)
}

/// 切换登录到目标账号并重启 WorkBuddy。
/// `merge` 默认 `true`：先把本机所有账号的本地会话 / 空间合并到目标账号；`false` 时只换登录态。
#[tauri::command]
pub fn switch_account(
    target_uid: String,
    variant: String,
    merge: Option<bool>,
) -> Result<Value, AppError> {
    switch::switch(&target_uid, &variant, merge).map_err(AppError::from)
}

/// 一键切换并迁移：合并本机所有账号的数据到目标账号 + 去重，再切到目标账号登录并重启。
#[tauri::command]
pub fn migrate_and_switch(
    target_uid: String,
    variant: String,
    confirm_uid: String,
) -> Result<Value, AppError> {
    switch::migrate_and_switch(&target_uid, &variant, &confirm_uid).map_err(AppError::from)
}

/// 某账号在本机数据库里的本地会话 / 空间数量（切换前提示用）。
#[tauri::command]
pub fn account_data_stats(variant: String, uid: String) -> Value {
    crate::infrastructure::sqlite::account_data_counts(paths::Variant::from_str(&variant), &uid)
}

/// 探测目录状态（是否存在 / 是否目录 / 是否为空目录），用于空间编辑移除目录前的提示。
#[tauri::command]
pub fn space_folder_probe(path: String) -> Value {
    spaces::folder_probe(&path)
}

/// 删除空目录（非空 / 符号链接 / 盘根等一律拒绝）。
#[tauri::command]
pub fn space_folder_delete_empty(path: String) -> Result<Value, AppError> {
    spaces::delete_empty_folder(&path).map_err(AppError::from)
}

/// 移除空间的单个项目目录：只删点中的这一条关联（可选同时删除空目录），其余目录保留。
#[tauri::command]
pub fn space_folder_remove(
    variant: String,
    space_id: String,
    path: String,
    delete_dir: Option<bool>,
) -> Result<Value, AppError> {
    spaces::remove_folder(&variant, &space_id, &path, delete_dir.unwrap_or(false))
        .map_err(AppError::from)
}

/// 系统信息：数据根是否存在、是否有登录态，用于前端首屏提示。
#[tauri::command]
pub fn system_status() -> Value {
    let cn_root = paths::Variant::Cn.data_root();
    let ai_root = paths::Variant::Ai.data_root();
    let cn = crate::platforms::workbuddy::accounts::auth::current_uid(paths::Variant::Cn);
    let ai = crate::platforms::workbuddy::accounts::auth::current_uid(paths::Variant::Ai);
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
