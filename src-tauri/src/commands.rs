use std::path::Path;
use tauri::State;
use tauri_plugin_dialog::DialogExt;
use tokio::sync::Semaphore;

use crate::compress;
use crate::types::{CompressRequest, CompressResult};

pub struct AppState {
    pub semaphore: Semaphore,
}

#[tauri::command]
pub async fn compress_task(
    request: CompressRequest,
    state: State<'_, AppState>,
) -> Result<CompressResult, String> {
    let _permit = state
        .semaphore
        .acquire()
        .await
        .map_err(|e| format!("获取许可失败: {e}"))?;

    // 在阻塞线程中执行压缩
    let result =
        tokio::task::spawn_blocking(move || compress::compress(&request))
            .await
            .map_err(|e| format!("任务执行失败: {e}"))?;

    result
}

#[tauri::command]
pub fn get_file_size(path: String) -> Result<u64, String> {
    std::fs::metadata(&path)
        .map(|m| m.len())
        .map_err(|e| format!("获取文件大小失败: {e}"))
}

#[tauri::command]
pub fn get_file_dir(path: String) -> Result<String, String> {
    Path::new(&path)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .ok_or_else(|| "获取目录失败".to_string())
}

#[tauri::command]
pub fn get_filename(path: String) -> Result<String, String> {
    Path::new(&path)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "获取文件名失败".to_string())
}

#[tauri::command]
pub fn get_file_ext(path: String) -> Result<String, String> {
    Path::new(&path)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "获取扩展名失败".to_string())
}

#[tauri::command]
pub async fn save_settings(settings: crate::types::Settings) -> Result<(), String> {
    let config_dir = dirs::config_dir()
        .ok_or("无法获取配置目录")?
        .join("yatu");
    std::fs::create_dir_all(&config_dir).map_err(|e| format!("创建配置目录失败: {e}"))?;
    let config_path = config_dir.join("settings.json");
    let json =
        serde_json::to_string_pretty(&settings).map_err(|e| format!("序列化失败: {e}"))?;
    std::fs::write(&config_path, json).map_err(|e| format!("写入配置失败: {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn load_settings() -> Result<crate::types::Settings, String> {
    let config_path = dirs::config_dir()
        .ok_or("无法获取配置目录")?
        .join("yatu")
        .join("settings.json");

    if !config_path.exists() {
        return Ok(crate::types::Settings::default());
    }

    let json = std::fs::read_to_string(&config_path).map_err(|e| format!("读取配置失败: {e}"))?;
    serde_json::from_str(&json).map_err(|e| format!("解析配置失败: {e}"))
}

#[tauri::command]
pub async fn open_in_explorer(path: String) -> Result<(), String> {
    let p = Path::new(&path);
    let dir = if p.is_file() {
        p.parent().unwrap_or(p)
    } else {
        p
    };

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(dir.to_string_lossy().to_string())
            .spawn()
            .map_err(|e| format!("打开资源管理器失败: {e}"))?;
    }

    Ok(())
}

#[tauri::command]
pub async fn select_files(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("图片", &["jpg", "jpeg", "png", "gif", "svg"])
        .pick_files(move |paths| {
            let result = paths
                .map(|ps| ps.iter().map(|p| p.to_string()).collect())
                .unwrap_or_default();
            let _ = tx.send(result);
        });
    rx.await.map_err(|e| format!("对话框取消: {e}"))
}

#[tauri::command]
pub async fn select_directory(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |path| {
        let result = path.map(|p| p.to_string());
        let _ = tx.send(result);
    });
    rx.await.map_err(|e| format!("对话框取消: {e}"))
}
