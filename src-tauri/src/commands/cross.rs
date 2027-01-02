use super::*;

/// 跨平台迁移可用平台清单：来源（全部支持会话的平台）与能否作为接收方。
#[tauri::command]
pub async fn cross_migrate_targets() -> Result<Value, AppError> {
    run_blocking_app(|| Ok(crate::application::migration::cross_migrate::targets_payload())).await
}

/// 列出某来源平台可迁移的会话（带上目标平台的「已迁移」标记）。
#[tauri::command]
pub async fn cross_migrate_sessions(
    source: String,
    variant: Option<String>,
    target: Option<String>,
) -> Result<Value, AppError> {
    run_blocking_app(move || {
        crate::application::migration::cross_migrate::sessions_payload(&source, variant.as_deref(), target.as_deref())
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
) -> Result<Value, AppError> {
    run_blocking_app(move || {
        crate::application::migration::cross_migrate::run(crate::application::migration::cross_migrate::RunInput {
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
