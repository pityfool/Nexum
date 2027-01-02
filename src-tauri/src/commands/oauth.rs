use super::*;
use crate::domain::error::AppError;

/// OAuth 登录发起（返回 loginId 与浏览器授权链接）。
#[tauri::command]
pub async fn oauth_start(variant: String) -> Result<Value, AppError> {
    crate::platforms::workbuddy::accounts::oauth::oauth_start(variant).await.map_err(AppError::from)
}

/// OAuth 轮询（等待扫码/授权完成，完成后自动入库）。
#[tauri::command]
pub async fn oauth_poll(login_id: String) -> Value {
    crate::platforms::workbuddy::accounts::oauth::oauth_poll(login_id).await
}

/// 全平台 OAuth 2.0 配置清单（内置公开配置 + 用户覆盖）。
#[tauri::command]
pub fn oauth2_configs() -> Value {
    crate::infrastructure::oauth2::configs_payload()
}

/// 更新某平台的 OAuth 2.0 配置。
#[tauri::command]
pub fn oauth2_update_config(platform: String, patch: Value) -> Result<Value, AppError> {
    crate::infrastructure::oauth2::update_config(&platform, &patch, false).map_err(AppError::from)
}

/// 恢复某平台的内置 OAuth 2.0 配置。
#[tauri::command]
pub fn oauth2_reset_config(platform: String) -> Result<Value, AppError> {
    crate::infrastructure::oauth2::update_config(&platform, &json!({}), true).map_err(AppError::from)
}

/// 发起标准 OAuth 2.0 授权码 + PKCE 登录（返回 authorizationUri）。
#[tauri::command]
pub async fn oauth2_start(platform: String) -> Result<Value, AppError> {
    crate::infrastructure::oauth2::oauth2_start(platform).await.map_err(AppError::from)
}

/// 轮询 OAuth 2.0 回调状态并完成令牌交换与凭据写回。
#[tauri::command]
pub async fn oauth2_poll(login_id: String) -> Value {
    crate::infrastructure::oauth2::oauth2_poll(login_id).await
}

/// 取消进行中的 OAuth 2.0 授权。
#[tauri::command]
pub fn oauth2_cancel(login_id: String) -> Value {
    crate::infrastructure::oauth2::oauth2_cancel(&login_id)
}

/// 使用 refresh_token 刷新 OAuth 2.0 令牌并写回平台凭据。
#[tauri::command]
pub async fn oauth2_refresh(platform: String, uid: String) -> Result<Value, AppError> {
    crate::infrastructure::oauth2::oauth2_refresh(&platform, &uid)
        .await
        .map_err(AppError::from)
}
