mod accounts;
mod agent_sessions;
mod app_detect;
mod application;
mod auth;
mod auth_file;
mod codebuddy_cli;
mod codebuddy_ide;
mod commands;
mod credential_expiry;
mod credential_probe;
mod cross_migrate;
mod db;
mod dedup;
mod fsutil;
mod infrastructure;
mod links;
mod md5;
mod migrate;
mod net;
mod oauth;
mod oauth2;
mod opener;
mod paths;
pub mod domain;
mod platforms;
pub mod ports;
mod process;
pub mod providers;
mod safe_storage;
mod session_dedup;
mod sessions;
mod settings;
mod spaces;
mod switch;
mod tool_accounts;
mod tool_process;
mod tool_sessions;
mod tool_spaces;
mod transcript;
mod updates;
mod vscode_ext;
mod workbuddy_models;
mod platform_models;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // 窗口由 Tauri 按 tauri.conf.json 在 setup 钩子之前创建完毕；
            // 这里补设 Windows 大图标与窗口类图标，修复任务栏显示默认系统图标的问题。
            #[cfg(windows)]
            {
                use tauri::Manager;
                if let Some(window) = app.get_webview_window("main") {
                    apply_windows_icon(&window);
                }
            }
            let _ = app;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::platforms_list,
            commands::list_accounts,
            commands::add_account,
            commands::capture_current_account,
            commands::update_account,
            commands::remove_account,
            commands::import_accounts,
            commands::export_accounts,
            commands::detect_current,
            commands::preview_migration,
            commands::run_migration,
            commands::switch_account,
            commands::migrate_and_switch,
            commands::merge_preview,
            commands::system_status,
            commands::account_data_stats,
            commands::oauth_start,
            commands::oauth_poll,
            commands::oauth2_configs,
            commands::oauth2_update_config,
            commands::oauth2_reset_config,
            commands::oauth2_start,
            commands::oauth2_poll,
            commands::oauth2_cancel,
            commands::oauth2_refresh,
            commands::get_settings,
            commands::update_settings,
            commands::check_update,
            commands::open_url,
            commands::open_app_dir,
            commands::open_backup_path,
            // 会话管理
            commands::sessions_list,
            commands::session_transcript,
            commands::session_update,
            commands::sessions_delete,
            commands::sessions_restore,
            commands::sessions_assign_space,
            commands::sessions_assign_group,
            commands::sessions_dedup_preview,
            commands::sessions_dedup_run,
            // 空间管理
            commands::spaces_list,
            commands::space_create,
            commands::space_update,
            commands::space_delete,
            commands::space_restore,
            commands::space_purge,
            commands::spaces_merge_duplicates,
            commands::space_folder_probe,
            commands::space_folder_delete_empty,
            commands::space_folder_remove,
            // 任务管理（任务分组）
            commands::task_groups_list,
            commands::task_group_create,
            commands::task_group_update,
            commands::task_group_delete,
            // 其它工具平台（CodeBuddy IDE / CodeBuddy CLI / VS Code CodeBuddy 插件）
            commands::codebuddy_ide_status,
            commands::codebuddy_ide_detect,
            commands::codebuddy_ide_switch,
            commands::codebuddy_cli_status,
            commands::codebuddy_cli_detect,
            commands::codebuddy_cli_switch,
            commands::vscode_ext_status,
            commands::vscode_ext_detect,
            commands::vscode_ext_switch,
            // 工具平台会话（只读）
            commands::tool_sessions_list,
            commands::tool_session_transcript,
            commands::tool_session_update,
            commands::tool_sessions_delete,
            commands::tool_sessions_restore,
            commands::tool_sessions_migrate_to_v51,
            commands::tool_sessions_dedup_preview,
            commands::tool_sessions_dedup_run,
            // 会话工作目录迁移（真写平台原始数据）
            commands::tool_session_migrate_workspace,
            commands::tool_session_probe_workspace,
            // 通用 AI 工具会话资产（Claude Code / Codex / Gemini CLI / Copilot CLI / Qoder CLI）
            commands::agent_sessions_list,
            commands::agent_session_transcript,
            commands::agent_session_update,
            commands::agent_session_set_title,
            commands::agent_session_set_workspace,
            commands::agent_sessions_delete,
            commands::agent_sessions_restore,
            commands::agent_sessions_dedup_preview,
            commands::agent_sessions_dedup_run,
            // 通用 AI 工具账号管理
            commands::agent_accounts_list,
            commands::agent_account_capture,
            commands::agent_account_switch,
            commands::agent_account_update,
            commands::agent_account_recapture,
            commands::agent_account_remove,
            commands::agent_account_probe,
            commands::account_probe,
            // 跨平台迁移
            commands::cross_migrate_targets,
            commands::cross_migrate_sessions,
            commands::cross_migrate_run,
            // 工具 / AI Agent 平台空间管理（工作空间 = 一组工作目录）
            commands::tool_spaces_list,
            commands::tool_space_create,
            commands::tool_space_update,
            commands::tool_space_delete,
            commands::tool_space_purge,
            commands::tool_spaces_merge_duplicates,
            commands::tool_space_probe,
            // 全平台原生模型配置管理
            commands::native_platform_models_list,
            commands::native_platform_models_save,
            commands::native_platform_models_batch_delete,
            commands::native_platform_models_test,
            // 自定义模型（WorkBuddy / VS Code CodeBuddy 插件）
            commands::platform_models_list,
            commands::platform_models_save,
            commands::platform_models_delete,
            commands::platform_models_batch_delete,
            commands::platform_models_batch_add,
            commands::platform_models_fetch_upstream,
            commands::platform_models_test,
            // 兼容旧命令：WorkBuddy 档位值（cn / ai）
            commands::workbuddy_models_list,
            commands::workbuddy_models_save,
            commands::workbuddy_models_delete,
            commands::workbuddy_models_batch_add,
            commands::workbuddy_models_fetch_upstream,
            commands::workbuddy_models_test,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Nexum");
}

/// 用 exe 内嵌的应用图标资源（RT_GROUP_ICON 32512）设置窗口大 / 小图标与窗口类图标。
#[cfg(windows)]
fn apply_windows_icon(window: &tauri::WebviewWindow) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, LoadImageW, SendMessageW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM,
        GET_CLASS_LONG_INDEX, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXICON,
        SM_CXSMICON, WM_SETICON,
    };

    /// Tauri 打包时写入 exe 的首个图标组资源 ID（与系统默认应用图标 ID 相同）。
    const APP_ICON_RESOURCE_ID: usize = 32512;

    let Ok(raw_hwnd) = window.hwnd() else {
        return;
    };
    // tauri 依赖的 windows 版本与本 crate 不同，这里只取裸句柄指针再构造本 crate 的 HWND。
    let hwnd = windows::Win32::Foundation::HWND(raw_hwnd.0);
    let hinst = unsafe { GetModuleHandleW(None) }
        .ok()
        .map(|m| HINSTANCE(m.0))
        .unwrap_or(HINSTANCE(std::ptr::null_mut()));
    let resource = PCWSTR(APP_ICON_RESOURCE_ID as *const u16);

    let apply = |size: i32, icon_type: u32, class_index: GET_CLASS_LONG_INDEX| {
        // SAFETY: hinst / resource 指向当前进程模块与合法资源 ID，hwnd 为当前窗口句柄。
        let Ok(handle) = (unsafe {
            LoadImageW(hinst, resource, IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
        }) else {
            return;
        };
        let raw = handle.0 as isize;
        unsafe {
            SendMessageW(hwnd, WM_SETICON, WPARAM(icon_type as usize), LPARAM(raw));
            SetClassLongPtrW(hwnd, class_index, raw);
        }
    };

    // 任务栏 / Alt+Tab 使用大图标，标题栏与窗口菜单使用小图标；尺寸取系统当前指标以适配 DPI。
    let big = unsafe { GetSystemMetrics(SM_CXICON) }.max(32);
    let small = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    apply(big, ICON_BIG, GCLP_HICON);
    apply(small, ICON_SMALL, GCLP_HICONSM);
}
