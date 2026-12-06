use super::{
    DeletedItem, Document, Note, SaveReport, StorageError, StorageState, ViewState, DOCUMENT_FILE,
    backups, now_ms, read_document, validate_document, with_storage, write_adjacent, write_json_file,
};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tauri::{AppHandle, WebviewWindow};

#[derive(PartialEq, Eq)]
struct FileStamp {
    length: u64,
    modified: SystemTime,
}

pub(super) struct PreparedRecovery {
    token: u64,
    source: PathBuf,
    source_stamp: FileStamp,
    primary_stamp: Option<FileStamp>,
}

#[derive(Serialize)]
struct NoteSummary {
    id: String,
    name: String,
    excerpt: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoverySummary {
    token: u64,
    name: String,
    timestamp: Option<u64>,
    group_count: usize,
    trash_count: usize,
    notes: Vec<NoteSummary>,
}

fn file_stamp(path: &Path) -> io::Result<Option<FileStamp>> {
    match fs::metadata(path) {
        Ok(info) => Ok(Some(FileStamp { length: info.len(), modified: info.modified()? })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn prepare(
    directory: &Path, state: &mut StorageState, source: PathBuf, timestamp: Option<u64>,
) -> Result<RecoverySummary, StorageError> {
    let source_stamp = file_stamp(&source)?.ok_or_else(|| StorageError::new("fileMissing"))?;
    let preview = backups::read_snapshot(&source)?.ok_or_else(|| StorageError::new("fileMissing"))?;
    let primary_stamp = file_stamp(&directory.join(DOCUMENT_FILE))?;
    if file_stamp(&source)?.as_ref() != Some(&source_stamp) {
        return Err(StorageError::new("sourceChanged"));
    }
    state.next_token += 1;
    let token = state.next_token;
    let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
    state.preview = Some(PreparedRecovery { token, source, source_stamp, primary_stamp });
    Ok(RecoverySummary {
        token, name, timestamp,
        group_count: preview.groups.len(),
        trash_count: preview.trash.len(),
        notes: preview.notes.into_iter().map(|note| NoteSummary {
            id: note.id,
            name: note.name,
            excerpt: note.blocks.iter().find(|block| !block.text.trim().is_empty())
                .map(|block| block.text.trim_start().chars().take(90).collect()).unwrap_or_default(),
        }).collect(),
    })
}

#[tauri::command]
pub(crate) async fn preview_backup(timestamp: u64, app: AppHandle) -> Result<RecoverySummary, StorageError> {
    with_storage(app, move |directory, state| {
        let backup = backups::list(directory).map_err(|_| StorageError::new("backupUnavailable"))?
            .into_iter().find(|backup| backup.timestamp == timestamp)
            .ok_or_else(|| StorageError::new("fileMissing"))?;
        prepare(directory, state, backup.path, Some(timestamp))
    }).await
}

#[tauri::command]
pub(crate) async fn preview_import(
    title: String, window: WebviewWindow, app: AppHandle,
) -> Result<Option<RecoverySummary>, StorageError> {
    #[cfg(windows)]
    {
        let owner = window.hwnd().map_err(|_| StorageError::new("fileError"))?.0 as usize;
        let path = tauri::async_runtime::spawn_blocking(move || super::choose_json_path(owner, &title, None))
            .await.map_err(|_| StorageError::new("fileError"))??;
        let Some(path) = path else { return Ok(None); };
        with_storage(app, move |directory, state| prepare(directory, state, path, None).map(Some)).await
    }
    #[cfg(not(windows))]
    {
        let _ = (title, window, app);
        Err(StorageError::new("fileError"))
    }
}

fn archive_damage(directory: &Path, main: &Path) -> io::Result<()> {
    let bytes = fs::read(main)?;
    for entry in fs::read_dir(directory)?.filter_map(Result::ok) {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("笔记-损坏-")
            && entry.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.len() == bytes.len() as u64)
            && fs::read(entry.path()).is_ok_and(|archived| archived == bytes)
        {
            return Ok(());
        }
    }
    let archived = directory.join(format!("笔记-损坏-{}.json", now_ms()));
    write_adjacent(&archived, false, |file| file.write_all(&bytes))
}

fn restore_note(destination: &mut Document, mut note: Note) {
    let restored_blocks: HashSet<_> = note.blocks.iter().map(|block| block.id.as_str()).collect();
    // Entries restored to the live list should no longer consume a second slot in the trash.
    destination.trash.retain_mut(|entry| match &mut entry.item {
        DeletedItem::Block { block, .. } => !restored_blocks.contains(block.id.as_str()),
        DeletedItem::Note { note: deleted, .. } => deleted.id != note.id,
        DeletedItem::Group { notes, .. } => {
            notes.retain(|deleted| deleted.note.id != note.id);
            true
        }
    });
    if let Some(current) = destination.notes.iter_mut().find(|current| current.id == note.id) {
        note.group_id = current.group_id.take();
        *current = note;
    } else {
        if !destination.groups.iter().any(|group| Some(&group.id) == note.group_id.as_ref()) {
            note.group_id = None;
        }
        destination.notes.push(note);
    }
}

#[tauri::command]
pub(crate) async fn apply_recovery(
    token: u64, note_id: Option<String>, view: Option<ViewState>, app: AppHandle,
) -> Result<SaveReport, StorageError> {
    with_storage(app, move |directory, state| {
        let prepared = state.preview.as_ref().filter(|item| item.token == token)
            .ok_or_else(|| StorageError::new("sourceChanged"))?;
        let main = directory.join(DOCUMENT_FILE);
        if file_stamp(&main)? != prepared.primary_stamp {
            return Err(StorageError::new("mainChanged"));
        }
        if file_stamp(&prepared.source)?.as_ref() != Some(&prepared.source_stamp) {
            return Err(StorageError::new("sourceChanged"));
        }
        let mut incoming = backups::read_snapshot(&prepared.source)?
            .ok_or_else(|| StorageError::new("fileMissing"))?;
        let mut previous = match read_document(&main) {
            Ok(document) => document,
            Err(error) if error.kind() == io::ErrorKind::InvalidData && note_id.is_none() => {
                archive_damage(directory, &main).map_err(|_| StorageError::new("archiveFailed"))?;
                None
            }
            Err(error) => return Err(super::main_read_error(error)),
        };
        if let Some(previous) = &previous {
            backups::keep(directory, previous, true)
                .map_err(|_| StorageError::new("recoveryBackupFailed"))?;
        }
        if let Some(id) = &note_id {
            let mut destination = match previous.take() {
                Some(document) => document,
                None if !state.has_primary => Document::default(),
                None => return Err(StorageError::new("mainChanged")),
            };
            let selected = incoming.notes.into_iter().find(|note| &note.id == id)
                .ok_or_else(|| StorageError::new("sourceChanged"))?;
            restore_note(&mut destination, selected);
            incoming = destination;
        }
        if let Some(view) = view {
            incoming.view = Some(view);
        }
        validate_document(&incoming)?;
        if file_stamp(&main)? != prepared.primary_stamp {
            return Err(StorageError::new("mainChanged"));
        }
        write_json_file(&main, &incoming, prepared.primary_stamp.is_some())?;
        state.has_primary = true;
        state.preview = None;
        Ok(SaveReport { backup_warning: backups::keep(directory, &incoming, false).is_err() })
    }).await
}

#[tauri::command]
pub(crate) async fn rebuild_document(document: Document, app: AppHandle) -> Result<SaveReport, StorageError> {
    with_storage(app, move |directory, state| {
        validate_document(&document)?;
        let main = directory.join(DOCUMENT_FILE);
        let stamp = file_stamp(&main)?;
        match read_document(&main) {
            Ok(None) => {}
            Ok(Some(_)) => return Err(StorageError::new("mainPresent")),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                archive_damage(directory, &main).map_err(|_| StorageError::new("archiveFailed"))?;
            }
            Err(error) => return Err(super::main_read_error(error)),
        }
        if file_stamp(&main)? != stamp {
            return Err(StorageError::new("mainChanged"));
        }
        write_json_file(&main, &document, stamp.is_some())?;
        state.has_primary = true;
        Ok(SaveReport { backup_warning: backups::keep(directory, &document, false).is_err() })
    }).await
}
