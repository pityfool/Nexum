//! Tauri 命令层：账号库管理 + 迁移预检/执行。

use serde::Deserialize;
use serde_json::Value;

use crate::{accounts, migrate, opener, paths, providers, settings, switch, updates};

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
