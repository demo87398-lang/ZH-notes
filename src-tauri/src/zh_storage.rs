use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, BufReader},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, WebviewWindow};

const SCHEMA_VERSION: u32 = 1;
const DOCUMENT_FILE: &str = "笔记.json";
const VIEW_FILE: &str = "界面.json";
const BACKUP_DIRECTORY: &str = "备份";
const BACKUP_INTERVAL_MS: u64 = 60 * 60 * 1000;
const BACKUP_LIMIT: usize = 8;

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

#[derive(Deserialize, Serialize)]
struct IndexedNote {
    index: usize,
    note: Note,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum DeletedItem {
    Block { index: usize, note_id: String, note_name: String, block: Block },
    Note { index: usize, note: Note },
    Group { index: usize, group: Group, notes: Vec<IndexedNote> },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct TrashEntry {
    id: String,
    deleted_at: u64,
    #[serde(flatten)]
    item: DeletedItem,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ViewState {
    selected_id: Option<String>,
    language: Option<String>,
    content_scroll: f64,
    tree_scroll: f64,
    font_size: Option<u16>,
    open_groups: BTreeMap<String, bool>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Document {
    version: u32,
    groups: Vec<Group>,
    notes: Vec<Note>,
    #[serde(default)]
    trash: Vec<TrashEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    view: Option<ViewState>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            groups: Vec::new(),
            notes: Vec::new(),
            trash: Vec::new(),
            view: None,
        }
    }
}

pub(crate) struct Storage {
    pub(crate) directory: PathBuf,
    write: Mutex<()>,
}

impl Storage {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self { directory, write: Mutex::new(()) }
    }
}

#[derive(Serialize)]
pub(crate) struct LoadedDocument {
    document: Document,
    view: ViewState,
    directory: PathBuf,
}

fn read_optional_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match File::open(path) {
        Ok(file) => serde_json::from_reader(BufReader::new(file)).map(Some).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    Ok(read_optional_json(path)?.unwrap_or_default())
}

fn write_adjacent(path: &Path, replace: bool, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let directory = path.parent().ok_or_else(|| io::Error::other("invalid data directory"))?;
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    write(temporary.as_file_mut())?;
    temporary.as_file().sync_all()?;
    let persisted = if replace { temporary.persist(path) } else { temporary.persist_noclobber(path) };
    persisted.map(|_| ()).map_err(|error| error.error)
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write_adjacent(path, true, |file| serde_json::to_writer(file, value).map_err(io::Error::other))
}

fn read_document(path: &Path) -> io::Result<Option<Document>> {
    let document = read_optional_json::<Document>(path)?;
    if let Some(document) = &document {
        validate_document(document)?;
    }
    Ok(document)
}

fn validate_document(document: &Document) -> io::Result<()> {
    if document.version != SCHEMA_VERSION {
        return Err(io::Error::other(format!("Unsupported document version {}", document.version)));
    }
    let mut seen = HashSet::new();
    let mut check_id = |id: &str| {
        if id.is_empty() || id.len() > 100
            || !id.bytes().all(|symbol| symbol.is_ascii_alphanumeric() || matches!(symbol, b'-' | b'_'))
            || !seen.insert(id.to_owned())
        {
            return Err(io::Error::other("Invalid or duplicate document ID"));
        }
        Ok(())
    };
    fn check_note(note: &Note, check_id: &mut impl FnMut(&str) -> io::Result<()>) -> io::Result<()> {
        check_id(&note.id)?;
        for block in &note.blocks {
            check_id(&block.id)?;
        }
        Ok(())
    }
    let groups: HashSet<_> = document.groups.iter().map(|group| group.id.as_str()).collect();
    for group in &document.groups {
        check_id(&group.id)?;
    }
    for note in &document.notes {
        check_note(note, &mut check_id)?;
        if note.group_id.as_deref().is_some_and(|parent| !groups.contains(parent)) {
            return Err(io::Error::other("A note references a missing category"));
        }
    }
    for entry in &document.trash {
        check_id(&entry.id)?;
        match &entry.item {
            DeletedItem::Block { block, .. } => check_id(&block.id)?,
            DeletedItem::Note { note, .. } => check_note(note, &mut check_id)?,
            DeletedItem::Group { group, notes, .. } => {
                check_id(&group.id)?;
                for indexed in notes {
                    check_note(&indexed.note, &mut check_id)?;
                }
            }
        }
    }
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn backup_path(directory: &Path, timestamp: u64) -> PathBuf {
    directory.join(BACKUP_DIRECTORY).join(format!("{timestamp}.json"))
}

fn backup_timestamps(directory: &Path) -> io::Result<Vec<u64>> {
    let entries = match fs::read_dir(directory.join(BACKUP_DIRECTORY)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut timestamps: Vec<u64> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
        .collect();
    timestamps.sort_unstable_by(|a, b| b.cmp(a));
    Ok(timestamps)
}

fn keep_backup(directory: &Path, document: &Document, backups: &[u64], force: bool) -> io::Result<()> {
    let now = now_ms();
    let latest = backups.first().copied().unwrap_or_default();
    if !force && latest != 0 && now.saturating_sub(latest) < BACKUP_INTERVAL_MS {
        return Ok(());
    }
    let path = backup_path(directory, now.max(latest.saturating_add(1)));
    write_adjacent(&path, false, |file| serde_json::to_writer(file, document).map_err(io::Error::other))?;
    for &timestamp in backups.iter().skip(BACKUP_LIMIT - 1) {
        let _ = fs::remove_file(backup_path(directory, timestamp));
    }
    Ok(())
}

async fn with_storage<T: Send + 'static>(
    app: AppHandle,
    operation: impl FnOnce(&Path) -> io::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let storage = app.state::<Storage>();
        let _write = storage.write.lock().map_err(|error| error.to_string())?;
        operation(&storage.directory).map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn load_document(app: AppHandle) -> Result<LoadedDocument, String> {
    with_storage(app, |directory| {
        let mut document = match read_document(&directory.join(DOCUMENT_FILE))? {
            Some(document) => {
                // Prepare an initial recovery point for notes created by older versions.
                if let Ok(backups) = backup_timestamps(directory) {
                    if backups.is_empty() {
                        let _ = keep_backup(directory, &document, &backups, false);
                    }
                }
                document
            }
            None if backup_timestamps(directory)?.is_empty() => Document::default(),
            None => return Err(io::Error::other("The main notes file is missing")),
        };
        let view = read_optional_json(&directory.join(VIEW_FILE)).ok().flatten()
            .or_else(|| document.view.take()).unwrap_or_default();
        document.view = None;
        Ok(LoadedDocument { document, view, directory: directory.to_path_buf() })
    }).await
}

#[tauri::command]
pub(crate) async fn save_document(document: Document, app: AppHandle) -> Result<(), String> {
    with_storage(app, move |directory| {
        validate_document(&document)?;
        let path = directory.join(DOCUMENT_FILE);
        let previous = read_document(&path)?;
        let backups = backup_timestamps(directory)?;
        if previous.is_none() && !backups.is_empty() {
            return Err(io::Error::other("The main notes file is missing"));
        }
        if let Some(previous) = &previous {
            keep_backup(directory, previous, &backups, false)?;
        }
        write_json(&path, &document)?;
        if previous.is_none() {
            keep_backup(directory, &document, &backups, false)?;
        }
        Ok(())
    }).await
}

#[tauri::command]
pub(crate) async fn save_view(view: ViewState, app: AppHandle) -> Result<(), String> {
    with_storage(app, move |directory| write_json(&directory.join(VIEW_FILE), &view)).await
}

#[tauri::command]
pub(crate) async fn list_backups(app: AppHandle) -> Result<Vec<u64>, String> {
    with_storage(app, |directory| {
        Ok(backup_timestamps(directory)?.into_iter().filter(|&timestamp| {
            matches!(read_document(&backup_path(directory, timestamp)), Ok(Some(_)))
        }).collect())
    }).await
}

#[tauri::command]
pub(crate) async fn restore_backup(timestamp: u64, app: AppHandle) -> Result<(), String> {
    with_storage(app, move |directory| {
        let document = read_document(&backup_path(directory, timestamp))?
            .ok_or_else(|| io::Error::other("Backup not found"))?;
        let path = directory.join(DOCUMENT_FILE);
        match read_document(&path) {
            Ok(Some(previous)) => keep_backup(directory, &previous, &backup_timestamps(directory)?, true)?,
            Ok(None) => {}
            Err(_) => {
                let mut broken = File::open(&path)?;
                let archived = directory.join(format!("笔记-损坏-{}.json", now_ms()));
                write_adjacent(&archived, false, |file| io::copy(&mut broken, file).map(|_| ()))?;
            }
        }
        write_json(&path, &document)
    }).await
}

#[cfg(windows)]
fn choose_copy_path(owner: usize, title: &str) -> io::Result<Option<PathBuf>> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetSaveFileNameW, OPENFILENAMEW, OFN_EXPLORER, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST,
    };
    let mut buffer = vec![0u16; 32768];
    let filename: Vec<u16> = "ZH便签-副本.json".encode_utf16().collect();
    buffer[..filename.len()].copy_from_slice(&filename);
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let filter: Vec<u16> = "JSON (*.json)\0*.json\0\0".encode_utf16().collect();
    let extension: Vec<u16> = "json\0".encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner as _,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: title.as_ptr(),
        lpstrFilter: filter.as_ptr(),
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } != 0 {
        let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
        return Ok(Some(PathBuf::from(OsString::from_wide(&buffer[..end]))));
    }
    let error = unsafe { CommDlgExtendedError() };
    if error == 0 { Ok(None) } else { Err(io::Error::other(format!("Windows save dialog: {error:#x}"))) }
}

#[tauri::command]
pub(crate) async fn save_copy(document: Document, title: String, window: WebviewWindow) -> Result<bool, String> {
    #[cfg(windows)]
    {
        let owner = window.hwnd().map_err(|error| error.to_string())?.0 as usize;
        tauri::async_runtime::spawn_blocking(move || {
            let save = || -> io::Result<bool> {
                validate_document(&document)?;
                let Some(path) = choose_copy_path(owner, &title)? else { return Ok(false); };
                write_adjacent(&path, false, |file| serde_json::to_writer(file, &document).map_err(io::Error::other))?;
                Ok(true)
            };
            save().map_err(|error| error.to_string())
        }).await.map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = (document, title, window);
        Err("Saving a copy is available on Windows".into())
    }
}
