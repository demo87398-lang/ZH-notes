#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod zh_storage;

use serde::{Deserialize, Serialize};
use std::{fs, io, path::{Path, PathBuf}};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;
use zh_storage::{read_json, write_json, Storage};

const WINDOW_FILE: &str = "窗口.json";
const TEST_DIRECTORY: &str = "ZH_NOTES_TEST_DATA_DIR";
const HIDDEN_TEST: &str = "ZH_NOTES_TEST_HIDDEN";

#[derive(Default, Deserialize, Serialize)]
struct Placement {
    normal: Option<WindowRect>,
    maximized: bool,
}

#[derive(Deserialize, Serialize)]
struct WindowRect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[tauri::command]
fn open_data_directory(storage: State<'_, Storage>) -> Result<(), String> {
    fs::create_dir_all(&storage.directory).map_err(|error| error.to_string())?;
    std::process::Command::new("explorer.exe")
        .arg(&storage.directory)
        .spawn()
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
fn copy_text(text: String, app: AppHandle) -> Result<(), String> {
    app.clipboard().write_text(text).map_err(|error| error.to_string())
}

fn test_hidden() -> bool {
    std::env::var_os(TEST_DIRECTORY).is_some() && std::env::var_os(HIDDEN_TEST).is_some()
}

#[tauri::command]
fn show_main(window: WebviewWindow) -> Result<(), String> {
    if !test_hidden() {
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn restore_window(window: &WebviewWindow, directory: &Path) {
    let Ok(placement) = read_json::<Placement>(&directory.join(WINDOW_FILE)) else {
        return;
    };
    if let Some(rect) = placement.normal {
        if let Ok(monitors) = window.available_monitors() {
            let screen_at_position = monitors.iter().find(|monitor| {
                let origin = monitor.position();
                let size = monitor.size();
                let x = i64::from(rect.x) - i64::from(origin.x);
                let y = i64::from(rect.y) - i64::from(origin.y);
                x >= 0 && x + 100 < i64::from(size.width) && y >= 0 && y + 50 < i64::from(size.height)
            });
            if let Some(monitor) = screen_at_position {
                let width = rect.width.clamp(320, monitor.size().width.max(320));
                let height = rect.height.clamp(260, monitor.size().height.max(260));
                let _ = window.set_size(PhysicalSize::new(width, height));
                let _ = window.set_position(PhysicalPosition::new(rect.x, rect.y));
            }
        }
    }
    if placement.maximized {
        let _ = window.maximize();
    }
}

fn remember_window(window: &WebviewWindow, directory: &Path) -> io::Result<()> {
    let path = directory.join(WINDOW_FILE);
    let mut placement = read_json::<Placement>(&path).unwrap_or_default();
    placement.maximized = window.is_maximized().unwrap_or_default();
    if !placement.maximized && !window.is_minimized().unwrap_or_default() {
        if let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) {
            placement.normal = Some(WindowRect { x: position.x, y: position.y, width: size.width, height: size.height });
        }
    }
    write_json(&path, &placement)
}

#[tauri::command]
fn exit_after_save(window: WebviewWindow, app: AppHandle, storage: State<'_, Storage>) {
    let _ = remember_window(&window, &storage.directory);
    app.exit(0);
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if !test_hidden() {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.unminimize();
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
        }))
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let directory = if let Some(path) = std::env::var_os(TEST_DIRECTORY) {
                PathBuf::from(path)
            } else {
                app.path().document_dir()?.join("ZH便签").join("数据")
            };
            let window = app.get_webview_window("main")
                .ok_or_else(|| io::Error::other("missing main window"))?;
            restore_window(&window, &directory);
            app.manage(Storage::new(directory));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            zh_storage::load_document, zh_storage::save_document, zh_storage::save_view,
            zh_storage::list_backups, zh_storage::save_copy,
            zh_storage::recovery::preview_backup, zh_storage::recovery::preview_import,
            zh_storage::recovery::apply_recovery, zh_storage::recovery::cancel_recovery,
            zh_storage::recovery::rebuild_document,
            open_data_directory, copy_text, show_main, exit_after_save
        ])
        .run(tauri::generate_context!())
        .expect("ZH便签 failed to start");
}
