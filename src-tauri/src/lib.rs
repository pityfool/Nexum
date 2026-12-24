mod accounts;
mod auth;
mod auth_file;
mod commands;
mod dedup;
mod fsutil;
mod links;
mod migrate;
mod paths;
mod process;
mod providers;
mod switch;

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
            commands::system_status,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Nexum");
}
