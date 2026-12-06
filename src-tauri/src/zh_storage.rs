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

#[path = "zh_backups.rs"]
mod backups;
#[path = "zh_recovery.rs"]
pub(crate) mod recovery;

const SCHEMA_VERSION: u32 = 1;
const DOCUMENT_FILE: &str = "笔记.json";
const VIEW_FILE: &str = "界面.json";

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Group {
    id: String,
    name: String,
    #[serde(default)]
    open: bool,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Note {
    id: String,
    group_id: Option<String>,
    name: String,
    blocks: Vec<Block>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Block {
    id: String,
    #[serde(default)]
    title: String,
    text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    collapsed: bool,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct IndexedNote {
    index: usize,
    note: Note,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum DeletedItem {
    Block { index: usize, note_id: String, note_name: String, block: Block },
    Note { index: usize, note: Note },
    Group { index: usize, group: Group, notes: Vec<IndexedNote> },
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct TrashEntry {
    id: String,
    deleted_at: u64,
    #[serde(flatten)]
    item: DeletedItem,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ViewState {
    selected_id: Option<String>,
    language: Option<String>,
    content_scroll: f64,
    tree_scroll: f64,
    font_size: Option<u16>,
    open_groups: BTreeMap<String, bool>,
}

#[derive(Clone, Deserialize, Serialize)]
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
    write: Mutex<StorageState>,
}

#[derive(Default)]
struct StorageState {
    has_primary: bool,
    preview: Option<recovery::PreparedRecovery>,
    next_token: u64,
}

impl StorageState {
    fn recovery_source(&self) -> Option<&Path> {
        self.preview.as_ref().map(recovery::PreparedRecovery::source)
    }
}

impl Storage {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self { directory, write: Mutex::new(StorageState::default()) }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoadedDocument {
    document: Document,
    view: ViewState,
    directory: PathBuf,
    backup_warning: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveReport {
    backup_warning: bool,
}

#[derive(Serialize)]
pub(crate) struct StorageError {
    code: &'static str,
}

impl StorageError {
    fn new(code: &'static str) -> Self {
        Self { code }
    }
}

impl From<io::Error> for StorageError {
    fn from(error: io::Error) -> Self {
        Self::new(match error.kind() {
            io::ErrorKind::PermissionDenied => "ioPermission",
            io::ErrorKind::StorageFull => "ioFull",
            io::ErrorKind::AlreadyExists => "fileExists",
            io::ErrorKind::NotFound => "fileMissing",
            io::ErrorKind::InvalidData => "invalidDocument",
            io::ErrorKind::Unsupported => "incompatibleDocument",
            _ if matches!(error.raw_os_error(), Some(32 | 33)) => "fileInUse",
            _ => "fileError",
        })
    }
}

fn read_optional_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match File::open(path) {
        Ok(file) => serde_json::from_reader(BufReader::new(file))
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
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
    write_json_file(path, value, true)
}

fn write_json_file(path: &Path, value: &impl Serialize, replace: bool) -> io::Result<()> {
    write_adjacent(path, replace, |file| serde_json::to_writer(file, value).map_err(io::Error::other))
}

fn read_document(path: &Path) -> io::Result<Option<Document>> {
    let document = read_optional_json::<Document>(path)?;
    if let Some(document) = &document {
        validate_document(document)?;
    }
    Ok(document)
}

fn validate_document(document: &Document) -> io::Result<()> {
    document_ids(document).map(drop)
}

fn document_ids(document: &Document) -> io::Result<HashSet<String>> {
    if document.version != SCHEMA_VERSION {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "Unsupported document version"));
    }
    let mut seen = HashSet::new();
    let mut check_id = |id: &str| {
        if id.is_empty() || id.len() > 100
            || !id.bytes().all(|symbol| symbol.is_ascii_alphanumeric() || matches!(symbol, b'-' | b'_'))
            || !seen.insert(id.to_owned())
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid or duplicate document ID"));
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
            return Err(io::Error::new(io::ErrorKind::InvalidData, "A note references a missing category"));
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
    Ok(seen)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn main_read_error(error: io::Error) -> StorageError {
    if error.kind() == io::ErrorKind::InvalidData {
        return StorageError::new("mainCorrupt");
    }
    error.into()
}

async fn with_storage<T: Send + 'static>(
    app: AppHandle,
    operation: impl FnOnce(&Path, &mut StorageState) -> Result<T, StorageError> + Send + 'static,
) -> Result<T, StorageError> {
    tauri::async_runtime::spawn_blocking(move || {
        let storage = app.state::<Storage>();
        let mut state = storage.write.lock().map_err(|_| StorageError::new("fileError"))?;
        operation(&storage.directory, &mut state)
    }).await.map_err(|_| StorageError::new("fileError"))?
}

#[tauri::command]
pub(crate) async fn load_document(app: AppHandle) -> Result<LoadedDocument, StorageError> {
    with_storage(app, |directory, state| {
        let (mut document, backup_warning) = match read_document(&directory.join(DOCUMENT_FILE)).map_err(main_read_error)? {
            Some(document) => {
                state.has_primary = true;
                let backup_warning = match backups::list(directory) {
                    Ok(files) if files.is_empty() => {
                        backups::keep(directory, &document, false, state.recovery_source()).is_err()
                    }
                    Ok(_) => false,
                    Err(_) => true,
                };
                (document, backup_warning)
            }
            None => {
                if state.has_primary || !backups::list(directory)
                    .map_err(|_| StorageError::new("backupUnavailable"))?.is_empty()
                {
                    return Err(StorageError::new("mainMissing"));
                }
                (Document::default(), false)
            }
        };
        let view = read_optional_json(&directory.join(VIEW_FILE)).ok().flatten()
            .or_else(|| document.view.take()).unwrap_or_default();
        document.view = None;
        Ok(LoadedDocument { document, view, directory: directory.to_path_buf(), backup_warning })
    }).await
}

#[tauri::command]
pub(crate) async fn save_document(document: Document, app: AppHandle) -> Result<SaveReport, StorageError> {
    with_storage(app, move |directory, state| {
        validate_document(&document)?;
        let path = directory.join(DOCUMENT_FILE);
        let previous = read_document(&path).map_err(main_read_error)?;
        if previous.is_none() && (state.has_primary || backups::list(directory).is_ok_and(|files| !files.is_empty())) {
            return Err(StorageError::new("mainMissing"));
        }
        let preview = state.preview.as_mut();
        if preview.as_ref().is_some_and(|preview| !preview.primary_matches(&path)) {
            return Err(StorageError::new("mainChanged"));
        }
        write_json_file(&path, &document, previous.is_some())?;
        // Keep the preview valid for our own saves while preserving its check for outside changes.
        if let Some(preview) = preview {
            preview.update_primary_stamp(&path);
        }
        state.has_primary = true;
        let backup_source = previous.as_ref().unwrap_or(&document);
        let backup_warning = backups::keep(directory, backup_source, false, state.recovery_source()).is_err();
        Ok(SaveReport { backup_warning })
    }).await
}

#[tauri::command]
pub(crate) async fn save_view(view: ViewState, app: AppHandle) -> Result<(), StorageError> {
    with_storage(app, move |directory, _| Ok(write_json(&directory.join(VIEW_FILE), &view)?)).await
}

#[tauri::command]
pub(crate) async fn list_backups(app: AppHandle) -> Result<Vec<u64>, StorageError> {
    with_storage(app, |directory, _| {
        let files = backups::list(directory).map_err(|_| StorageError::new("backupUnavailable"))?;
        Ok(files.into_iter().filter(|backup| {
            matches!(backups::read_snapshot(&backup.path), Ok(Some(_)))
        }).map(|backup| backup.timestamp).collect())
    }).await
}

#[cfg(windows)]
fn choose_json_path(owner: usize, title: &str, suggested: Option<&str>) -> io::Result<Option<PathBuf>> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OPENFILENAMEW,
        OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    };
    let mut buffer = vec![0u16; 32768];
    if let Some(name) = suggested {
        for (target, unit) in buffer.iter_mut().take(255).zip(name.encode_utf16()) {
            *target = unit;
        }
    }
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let filter: Vec<u16> = if suggested.is_some() {
        "JSON (*.json)\0*.json\0\0"
    } else {
        "JSON (*.json; *.json.gz)\0*.json;*.json.gz\0\0"
    }.encode_utf16().collect();
    let extension: Vec<u16> = "json\0".encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner as _,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: title.as_ptr(),
        lpstrFilter: filter.as_ptr(),
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST
            | if suggested.is_some() { 0 } else { OFN_FILEMUSTEXIST },
        ..Default::default()
    };
    let accepted = unsafe {
        if suggested.is_some() { GetSaveFileNameW(&mut dialog) } else { GetOpenFileNameW(&mut dialog) }
    };
    if accepted != 0 {
        let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
        return Ok(Some(PathBuf::from(OsString::from_wide(&buffer[..end]))));
    }
    let error = unsafe { CommDlgExtendedError() };
    if error == 0 { Ok(None) } else { Err(io::Error::other(format!("Windows save dialog: {error:#x}"))) }
}

#[tauri::command]
pub(crate) async fn save_copy(
    document: Document, title: String, suggested_name: String, window: WebviewWindow,
) -> Result<bool, StorageError> {
    #[cfg(windows)]
    {
        let owner = window.hwnd().map_err(|_| StorageError::new("fileError"))?.0 as usize;
        tauri::async_runtime::spawn_blocking(move || {
            validate_document(&document)?;
            let Some(path) = choose_json_path(owner, &title, Some(&suggested_name))? else { return Ok(false); };
            write_json_file(&path, &document, false)?;
            Ok(true)
        }).await.map_err(|_| StorageError::new("fileError"))?
    }
    #[cfg(not(windows))]
    {
        let _ = (document, title, suggested_name, window);
        Err(StorageError::new("fileError"))
    }
}
