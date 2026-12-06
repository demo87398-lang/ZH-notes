use super::{Document, now_ms, read_optional_json, validate_document, write_adjacent};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader},
    path::{Path, PathBuf},
};

const DIRECTORY: &str = "备份";
const RECOVERY_PREFIX: &str = "恢复前-";
const HOUR_MS: u64 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;
const RECENT_LIMIT: usize = 8;
const DAILY_LIMIT: u64 = 7;

pub(super) struct Backup {
    pub(super) timestamp: u64,
    pub(super) path: PathBuf,
    recovery: bool,
}

pub(super) fn list(directory: &Path) -> io::Result<Vec<Backup>> {
    let entries = match fs::read_dir(directory.join(DIRECTORY)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut backups: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let recovery_name = name.strip_prefix(RECOVERY_PREFIX);
            let name = recovery_name.unwrap_or(name);
            let timestamp: u64 = name.strip_suffix(".json.gz").or_else(|| name.strip_suffix(".json"))?.parse().ok()?;
            if timestamp == 0 || timestamp >= 8_640_000_000_000_000 {
                return None;
            }
            Some(Backup { timestamp, path: entry.path(), recovery: recovery_name.is_some() })
        })
        .collect();
    backups.sort_unstable_by_key(|backup| std::cmp::Reverse(backup.timestamp));
    Ok(backups)
}

pub(super) fn read_snapshot(path: &Path) -> io::Result<Option<Document>> {
    let document: Option<Document> = if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("gz")) {
        match File::open(path) {
            Ok(file) => serde_json::from_reader(GzDecoder::new(BufReader::new(file)))
                .map(Some)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        }
    } else {
        read_optional_json(path)?
    };
    if let Some(document) = &document {
        validate_document(document)?;
    }
    Ok(document)
}

fn same_content(first: &Document, second: &Document) -> bool {
    first.notes == second.notes && first.trash == second.trash
        && first.groups.iter().map(|g| (&g.id, &g.name)).eq(second.groups.iter().map(|g| (&g.id, &g.name)))
}

pub(super) fn keep(directory: &Path, document: &Document, protected_source: Option<&Path>) -> io::Result<()> {
    keep_snapshot(directory, document, protected_source, false)
}

pub(super) fn keep_before_recovery(
    directory: &Path, document: &Document, protected_source: Option<&Path>,
) -> io::Result<()> {
    keep_snapshot(directory, document, protected_source, true)
}

fn keep_snapshot(
    directory: &Path, document: &Document, protected_source: Option<&Path>, recovery: bool,
) -> io::Result<()> {
    let now = now_ms();
    let mut backups = list(directory)?;
    if let Some(latest) = backups.iter().find(|backup| backup.recovery == recovery) {
        let age = now.saturating_sub(latest.timestamp);
        if !recovery && age < HOUR_MS {
            return Ok(());
        }
        if (!recovery || age < HOUR_MS)
            && read_snapshot(&latest.path).is_ok_and(|prior| prior.is_some_and(|prior| same_content(document, &prior)))
        {
            return Ok(());
        }
    }

    let timestamp = backups.first().map_or(now, |latest| now.max(latest.timestamp + 1));
    let prefix = if recovery { RECOVERY_PREFIX } else { "" };
    let path = directory.join(DIRECTORY).join(format!("{prefix}{timestamp}.json.gz"));
    write_adjacent(&path, false, |file| {
        let mut encoder = GzEncoder::new(file, Compression::fast());
        serde_json::to_writer(&mut encoder, document).map_err(io::Error::other)?;
        encoder.finish().map(|_| ())
    })?;
    backups.insert(0, Backup { timestamp, path, recovery });

    for backup in backups.iter().filter(|backup| backup.recovery) {
        if now.saturating_sub(backup.timestamp) / DAY_MS >= DAILY_LIMIT
            && protected_source != Some(backup.path.as_path())
        {
            let _ = fs::remove_file(&backup.path);
        }
    }
    if recovery {
        return Ok(());
    }
    // A file can be retained both as a recent snapshot and as a daily restore point.
    let mut days = HashSet::new();
    for (index, backup) in backups.iter().filter(|backup| !backup.recovery).enumerate() {
        let day = now.saturating_sub(backup.timestamp) / DAY_MS;
        let daily = day < DAILY_LIMIT && days.insert(day);
        if index >= RECENT_LIMIT && !daily && protected_source != Some(backup.path.as_path()) {
            let _ = fs::remove_file(&backup.path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_storage::{Group, write_json_file};

    #[test]
    fn active_source_survives_recovery_backups_until_released() {
        let data = tempfile::tempdir().unwrap();
        let directory = data.path();
        let folder = directory.join(DIRECTORY);
        fs::create_dir(&folder).unwrap();
        let source = folder.join(format!("{RECOVERY_PREFIX}{}.json", now_ms() - 8 * DAY_MS));
        write_json_file(&source, &Document::default(), false).unwrap();
        let mut document = Document::default();
        document.groups.push(Group { id: "group".into(), name: String::new(), open: false });

        keep_before_recovery(directory, &document, Some(&source)).unwrap();
        assert!(source.is_file());

        document.groups[0].name = "After recovery".into();
        keep(directory, &document, None).unwrap();
        assert!(!source.exists());
        assert_eq!(list(directory).unwrap().len(), 2);
    }

    #[test]
    fn recovery_checkpoints_do_not_displace_hourly_backups() {
        let data = tempfile::tempdir().unwrap();
        let directory = data.path();
        let folder = directory.join(DIRECTORY);
        fs::create_dir(&folder).unwrap();
        let now = now_ms();
        let mut document = Document::default();
        let hourly: Vec<_> = (1..=RECENT_LIMIT)
            .map(|hour| folder.join(format!("{}.json", now - hour as u64 * HOUR_MS)))
            .collect();
        for path in &hourly {
            write_json_file(path, &document, false).unwrap();
        }
        document.groups.push(Group { id: "group".into(), name: String::new(), open: false });
        for index in 0..5 {
            document.groups[0].name = format!("Before recovery {index}");
            keep_before_recovery(directory, &document, Some(&hourly[2])).unwrap();
        }

        assert!(hourly.iter().all(|path| path.is_file()));
        let backups = list(directory).unwrap();
        assert_eq!(backups.iter().filter(|backup| backup.recovery).count(), 5);
        let latest = read_snapshot(&backups[0].path).unwrap().unwrap();
        assert!(same_content(&latest, &document));

        document.groups[0].name = "After ordinary edit".into();
        keep(directory, &document, None).unwrap();
        assert!(hourly[..7].iter().all(|path| path.is_file()));
        assert!(!hourly[7].exists());
    }
}
