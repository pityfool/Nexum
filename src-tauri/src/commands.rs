//! Tauri 命令层：账号库管理 + 迁移预检/执行。

use serde::Deserialize;
use serde_json::Value;

use crate::{accounts, migrate, paths, providers, switch};

/// 可用平台列表（含能力矩阵与状态），供前端侧边栏渲染。
#[tauri::command]
pub fn platforms_list() -> Value {
    providers::platforms_payload()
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

/// 切换登录到目标账号（不动数据归属），并重启 WorkBuddy。
#[tauri::command]
pub fn switch_account(target_uid: String, variant: String) -> Result<Value, String> {
    switch::switch(&target_uid, &variant)
}

/// 一键切换并迁移：迁移当前账号数据到目标账号 + 去重，再切到目标账号登录并重启。
#[tauri::command]
pub fn migrate_and_switch(
    target_uid: String,
    variant: String,
    confirm_uid: String,
) -> Result<Value, String> {
    switch::migrate_and_switch(&target_uid, &variant, &confirm_uid)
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

#[allow(dead_code)]
#[derive(Deserialize)]
pub struct _Unused;
