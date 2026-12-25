mod accounts;
mod auth;
mod auth_file;
mod commands;
mod db;
mod dedup;
mod fsutil;
mod links;
mod migrate;
mod net;
mod oauth;
mod opener;
mod paths;
mod process;
mod providers;
mod sessions;
mod settings;
mod spaces;
mod switch;
mod updates;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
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
            commands::get_settings,
            commands::update_settings,
            commands::check_update,
            commands::open_url,
            commands::open_app_dir,
            commands::open_backup_path,
            // 会话管理
            commands::sessions_list,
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running Nexum");
}
