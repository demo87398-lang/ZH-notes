use super::{
    DeletedItem, Document, Note, SaveReport, StorageError, StorageState, ViewState, DOCUMENT_FILE,
    backups, document_ids, now_ms, read_document, validate_document, with_storage, write_adjacent,
    write_json_file,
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
    checkpoint_saved: bool,
}

impl PreparedRecovery {
    pub(super) fn source(&self) -> &Path {
        &self.source
    }

    pub(super) fn primary_matches(&self, path: &Path) -> bool {
        file_stamp(path).is_ok_and(|stamp| stamp == self.primary_stamp)
    }

    pub(super) fn update_primary_stamp(&mut self, path: &Path) {
        if let Ok(Some(stamp)) = file_stamp(path) {
            self.primary_stamp = Some(stamp);
        }
    }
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
    state.preview = Some(PreparedRecovery { token, source, source_stamp, primary_stamp, checkpoint_saved: false });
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

fn restore_note(destination: &mut Document, mut note: Note) -> io::Result<()> {
    let restored_blocks: HashSet<_> = note.blocks.iter().map(|block| block.id.as_str()).collect();
    // Entries restored to the live list should no longer consume a second slot in the trash.
    destination.trash.retain_mut(|entry| match &mut entry.item {
        DeletedItem::Block { block, note_id, .. } => {
            note_id != &note.id || !restored_blocks.contains(block.id.as_str())
        }
        DeletedItem::Note { note: deleted, .. } => deleted.id != note.id,
        DeletedItem::Group { notes, .. } => {
            notes.retain(|deleted| deleted.note.id != note.id);
            true
        }
    });
    let current = destination.notes.iter().position(|current| current.id == note.id);
    let mut occupied = document_ids(destination)?;
    if let Some(index) = current {
        for block in &destination.notes[index].blocks {
            occupied.remove(&block.id);
        }
    }
    occupied.insert(note.id.clone());
    let mut reserved = occupied.clone();
    reserved.extend(note.blocks.iter().map(|block| block.id.clone()));
    for block in &mut note.blocks {
        if occupied.contains(&block.id) {
            loop {
                let id = uuid::Uuid::new_v4().to_string();
                if reserved.insert(id.clone()) {
                    block.id = id;
                    break;
                }
            }
        }
    }
    if let Some(index) = current {
        note.group_id = destination.notes[index].group_id.take();
        destination.notes[index] = note;
    } else {
        if !destination.groups.iter().any(|group| Some(&group.id) == note.group_id.as_ref()) {
            note.group_id = None;
        }
        destination.notes.push(note);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn apply_recovery(
    token: u64, note_id: Option<String>, view: Option<ViewState>, app: AppHandle,
) -> Result<SaveReport, StorageError> {
    with_storage(app, move |directory, state| {
        let prepared = state.preview.as_ref().filter(|item| item.token == token)
            .ok_or_else(|| StorageError::new("sourceChanged"))?;
        let main = directory.join(DOCUMENT_FILE);
        let primary_stamp = file_stamp(&main)?;
        if file_stamp(&prepared.source)?.as_ref() != Some(&prepared.source_stamp) {
            return Err(StorageError::new("sourceChanged"));
        }
        let mut incoming = backups::read_snapshot(&prepared.source)?
            .ok_or_else(|| StorageError::new("fileMissing"))?;
        let (previous, archive) = match read_document(&main) {
            Ok(None) if view.is_some() && state.has_primary => {
                return Err(StorageError::new("mainMissing"));
            }
            Ok(document) => (document, false),
            Err(error) if error.kind() == io::ErrorKind::InvalidData
                && note_id.is_none() && view.is_none() => (None, true),
            Err(error) => return Err(super::main_read_error(error)),
        };
        if primary_stamp != prepared.primary_stamp {
            return Err(StorageError::new("mainChanged"));
        }
        if let Some(id) = &note_id {
            let mut destination = match &previous {
                Some(document) => document.clone(),
                None if !state.has_primary => Document::default(),
                None => return Err(StorageError::new("mainChanged")),
            };
            let selected = incoming.notes.into_iter().find(|note| &note.id == id)
                .ok_or_else(|| StorageError::new("sourceChanged"))?;
            restore_note(&mut destination, selected)?;
            incoming = destination;
        }
        if let Some(view) = view {
            incoming.view = Some(view);
        }
        validate_document(&incoming)?;
        if !prepared.primary_matches(&main) {
            return Err(StorageError::new("mainChanged"));
        }
        if archive {
            archive_damage(directory, &main).map_err(|_| StorageError::new("archiveFailed"))?;
        }
        if !prepared.checkpoint_saved || note_id.is_none() {
            if let Some(previous) = &previous {
                backups::keep_before_recovery(directory, previous, state.recovery_source())
                    .map_err(|_| StorageError::new("recoveryBackupFailed"))?;
            }
        }
        if file_stamp(&main)? != primary_stamp {
            return Err(StorageError::new("mainChanged"));
        }
        write_json_file(&main, &incoming, primary_stamp.is_some())?;
        state.has_primary = true;
        if note_id.is_none() {
            state.preview = None;
        } else if let Some(preview) = &mut state.preview {
            preview.update_primary_stamp(&main);
            preview.checkpoint_saved |= previous.is_some();
        }
        let backup_warning = previous.is_none() && match backups::list(directory) {
            Ok(files) if files.is_empty() => backups::keep(directory, &incoming, state.recovery_source()).is_err(),
            Ok(_) => false,
            Err(_) => true,
        };
        Ok(SaveReport { backup_warning })
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_storage::Block;

    fn note(id: &str, block_id: &str, text: &str) -> Note {
        Note {
            id: id.into(),
            name: id.into(),
            group_id: None,
            blocks: vec![Block {
                id: block_id.into(),
                title: String::new(),
                text: text.into(),
                collapsed: false,
            }],
        }
    }

    #[test]
    fn restoring_a_note_preserves_a_block_recovered_into_another_note() {
        let mut destination = Document::default();
        destination.notes.push(note("recovered", "shared-block", "latest edit"));

        restore_note(&mut destination, note("original", "shared-block", "backup text")).unwrap();

        validate_document(&destination).unwrap();
        assert_eq!(destination.notes[0].blocks[0].id, "shared-block");
        assert_eq!(destination.notes[0].blocks[0].text, "latest edit");
        assert_ne!(destination.notes[1].blocks[0].id, "shared-block");
        assert_eq!(destination.notes[1].blocks[0].text, "backup text");
    }

    #[test]
    fn restoring_the_same_note_keeps_its_block_identity() {
        let mut destination = Document::default();
        destination.notes.push(note("original", "same-block", "latest edit"));

        restore_note(&mut destination, note("original", "same-block", "backup text")).unwrap();

        validate_document(&destination).unwrap();
        assert_eq!(destination.notes.len(), 1);
        assert_eq!(destination.notes[0].blocks[0].id, "same-block");
        assert_eq!(destination.notes[0].blocks[0].text, "backup text");
    }
}

#[tauri::command]
pub(crate) async fn cancel_recovery(token: u64, app: AppHandle) -> Result<(), StorageError> {
    with_storage(app, move |_, state| {
        if state.preview.as_ref().is_some_and(|preview| preview.token == token) {
            state.preview = None;
        }
        Ok(())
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
        if let Some(preview) = &mut state.preview {
            preview.update_primary_stamp(&main);
        }
        Ok(SaveReport {
            backup_warning: backups::keep(directory, &document, state.recovery_source()).is_err(),
        })
    }).await
}
