use super::*;
use crate::domain::error::AppError;

/// 列出某平台原生模型配置（API Key 脱敏）。
#[tauri::command]
pub fn native_platform_models_list(platform: String) -> Result<Value, AppError> {
    crate::platforms::models::list(&platform).map_err(AppError::from)
}

/// 新增 / 编辑某平台原生模型配置。
#[tauri::command]
pub fn native_platform_models_save(
    platform: String,
    model: Value,
    previous_id: Option<String>,
) -> Result<Value, AppError> {
    crate::platforms::models::save(&platform, model, previous_id).map_err(AppError::from)
}

/// 批量删除某平台原生模型配置（一次备份、一次写入）。
#[tauri::command]
pub fn native_platform_models_batch_delete(
    platform: String,
    ids: Vec<String>,
) -> Result<Value, AppError> {
    crate::platforms::models::batch_delete(&platform, ids).map_err(AppError::from)
}

/// 测试某平台原生模型的连通性（密钥仅在后端读取）。
#[tauri::command]
pub async fn native_platform_models_test(
    platform: String,
    model_id: String,
    url: String,
    api: String,
) -> Result<Value, AppError> {
    crate::platforms::models::test_model(&platform, &model_id, &url, &api)
        .await
        .map_err(AppError::from)
}

/// 列出某个目标（`workbuddy-cn` / `workbuddy-ai` / `vscode-codebuddy`）的自定义模型（API Key 脱敏）。
#[tauri::command]
pub fn platform_models_list(target: String) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::list(&target).map_err(AppError::from)
}

/// 新增 / 更新一条自定义模型配置（`previousId` 存在表示编辑并允许改 id）。
#[tauri::command]
pub fn platform_models_save(
    target: String,
    model: Value,
    previous_id: Option<String>,
) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::save(&target, model, previous_id).map_err(AppError::from)
}

/// 删除一条自定义模型配置。
#[tauri::command]
pub fn platform_models_delete(target: String, id: String) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::delete(&target, &id).map_err(AppError::from)
}

/// 批量删除自定义模型配置（一次备份、一次写入）。
#[tauri::command]
pub fn platform_models_batch_delete(target: String, ids: Vec<String>) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::batch_delete(&target, ids).map_err(AppError::from)
}

/// 批量添加自定义模型（从上游拉取的模型列表里勾选的条目）。
#[tauri::command]
pub fn platform_models_batch_add(
    target: String,
    entries: Vec<Value>,
    template: Value,
    api_key_from: Option<String>,
) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::batch_add(&target, entries, template, api_key_from)
        .map_err(AppError::from)
}

/// 从上游中转站拉取可用模型列表（`GET <base>/models`）。
#[tauri::command]
pub async fn platform_models_fetch_upstream(
    target: String,
    url: String,
    api_key: Option<String>,
    api_key_from: Option<String>,
) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::fetch_upstream(&target, &url, api_key, api_key_from)
        .await
        .map_err(AppError::from)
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
) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::test_model(
        &target,
        &url,
        &model_id,
        use_custom_protocol,
        &api,
        api_key,
        api_key_from,
    )
    .await
    .map_err(AppError::from)
}

// ---------------------------------------------------------------------------
// 兼容旧命令：WorkBuddy 档位值（`cn` / `ai`）
// ---------------------------------------------------------------------------

/// 列出某档位的自定义模型（API Key 脱敏）。
#[tauri::command]
pub fn workbuddy_models_list(variant: String) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::list(&variant).map_err(AppError::from)
}

/// 新增 / 更新一条自定义模型配置（`previousId` 存在表示编辑并允许改 id）。
#[tauri::command]
pub fn workbuddy_models_save(
    variant: String,
    model: Value,
    previous_id: Option<String>,
) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::save(&variant, model, previous_id).map_err(AppError::from)
}

/// 删除一条自定义模型配置。
#[tauri::command]
pub fn workbuddy_models_delete(variant: String, id: String) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::delete(&variant, &id).map_err(AppError::from)
}

/// 批量添加自定义模型（从上游拉取的模型列表里勾选的条目）。
#[tauri::command]
pub fn workbuddy_models_batch_add(
    variant: String,
    entries: Vec<Value>,
    template: Value,
    api_key_from: Option<String>,
) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::batch_add(&variant, entries, template, api_key_from)
        .map_err(AppError::from)
}

/// 从上游中转站拉取可用模型列表（`GET <base>/models`）。
#[tauri::command]
pub async fn workbuddy_models_fetch_upstream(
    variant: String,
    url: String,
    api_key: Option<String>,
    api_key_from: Option<String>,
) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::fetch_upstream(&variant, &url, api_key, api_key_from)
        .await
        .map_err(AppError::from)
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
) -> Result<Value, AppError> {
    crate::platforms::workbuddy::models::test_model(
        &variant,
        &url,
        &model_id,
        use_custom_protocol,
        &api,
        api_key,
        api_key_from,
    )
    .await
    .map_err(AppError::from)
}

#[allow(dead_code)]
#[derive(Deserialize)]
pub struct _Unused;
