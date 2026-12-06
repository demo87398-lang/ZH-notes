#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;

const SCHEMA_VERSION: u32 = 1;
const DOCUMENT_FILE: &str = "笔记.json";
const WINDOW_FILE: &str = "窗口.json";
const TEST_DIRECTORY: &str = "ZH_NOTES_TEST_DATA_DIR";
const HIDDEN_TEST: &str = "ZH_NOTES_TEST_HIDDEN";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Group {
    id: String,
    name: String,
    #[serde(default)]
    open: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    id: String,
    group_id: Option<String>,
    name: String,
    blocks: Vec<Block>,
}

#[derive(Deserialize, Serialize)]
struct Block {
    id: String,
    #[serde(default)]
    title: String,
    text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    collapsed: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct ViewState {
    selected_id: Option<String>,
    language: Option<String>,
    content_scroll: f64,
    tree_scroll: f64,
}

#[derive(Deserialize, Serialize)]
struct Document {
    version: u32,
    groups: Vec<Group>,
    notes: Vec<Note>,
    #[serde(default)]
    view: ViewState,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            groups: Vec::new(),
            notes: Vec::new(),
            view: ViewState::default(),
        }
    }
}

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

struct Storage {
    directory: PathBuf,
    write: Mutex<()>,
}

#[derive(Serialize)]
struct LoadedDocument {
    document: Document,
    directory: PathBuf,
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match File::open(path) {
        Ok(file) => serde_json::from_reader(BufReader::new(file)).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

// Write beside the destination so an interrupted save leaves the previous document readable.
fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let directory = path.parent().ok_or_else(|| io::Error::other("invalid data directory"))?;
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(temporary.as_file_mut(), value).map_err(io::Error::other)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn validate_document(document: &Document) -> Result<(), String> {
    if document.version != SCHEMA_VERSION {
        return Err(format!("Unsupported document version {}", document.version));
    }
    let mut seen = HashSet::new();
    for id in document.groups.iter().map(|group| &group.id)
        .chain(document.notes.iter().map(|note| &note.id))
        .chain(document.notes.iter().flat_map(|note| note.blocks.iter().map(|block| &block.id)))
    {
        if id.is_empty() || id.len() > 100
            || !id.bytes().all(|symbol| symbol.is_ascii_alphanumeric() || matches!(symbol, b'-' | b'_'))
            || !seen.insert(id)
        {
            return Err("Invalid or duplicate document ID".into());
        }
    }
    let groups: HashSet<_> = document.groups.iter().map(|group| group.id.as_str()).collect();
    if document.notes.iter().filter_map(|note| note.group_id.as_deref()).any(|parent| !groups.contains(parent)) {
        return Err("A note references a missing category".into());
    }
    Ok(())
}

#[tauri::command]
fn load_document(storage: State<'_, Storage>) -> Result<LoadedDocument, String> {
    let document = read_json(&storage.directory.join(DOCUMENT_FILE))
        .map_err(|error| error.to_string())?;
    validate_document(&document)?;
    Ok(LoadedDocument { document, directory: storage.directory.clone() })
}

#[tauri::command]
fn save_document(document: Document, storage: State<'_, Storage>) -> Result<(), String> {
    validate_document(&document)?;
    let _write = storage.write.lock().map_err(|error| error.to_string())?;
    write_json(&storage.directory.join(DOCUMENT_FILE), &document).map_err(|error| error.to_string())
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
            app.manage(Storage { directory, write: Mutex::new(()) });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            load_document, save_document, open_data_directory, copy_text, show_main, exit_after_save
        ])
        .run(tauri::generate_context!())
        .expect("ZH便签 failed to start");
}
