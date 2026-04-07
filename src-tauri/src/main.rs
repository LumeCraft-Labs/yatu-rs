#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod compress;
mod types;

use commands::AppState;
use tokio::sync::Semaphore;

fn main() {
    let cpu_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    let concurrency = cpu_count.saturating_sub(1).max(1);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .manage(AppState {
            semaphore: Semaphore::new(concurrency),
        })
        .invoke_handler(tauri::generate_handler![
            commands::compress_task,
            commands::get_file_size,
            commands::get_file_dir,
            commands::get_filename,
            commands::get_file_ext,
            commands::save_settings,
            commands::load_settings,
            commands::open_in_explorer,
            commands::select_files,
            commands::select_directory,
        ])
        .run(tauri::generate_context!())
        .expect("启动应用失败");
}
