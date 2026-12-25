mod images;

pub use images::{KeptFault, ListKeptImagesError, UnreadableKept};
pub(crate) use images::{KeptImages, kept_images, unreadable};

use artisan_api::DatabaseRollback;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const BACKUPS_KEPT: usize = 2;
const BACKUP_DAYS: u64 = 30;
const ASIDES_KEPT: usize = 2;
const COMPANIONS: [&str; 3] = ["-wal", "-shm", "-journal"];
const PARTIAL: &str = ".partial";
const AHEAD: &str = "copied-ahead";
const AHEAD_MARK: &str = "copied-ahead.json";
const ATTEMPT: &str = "upgrading";
const NOTICE: &str = "rollback";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Backup { version: usize },
    Aside { found: usize, attempt: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Retained {
    pub(crate) kind: Kind,
    pub(crate) path: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum RetainedError {
    #[error("list the databases kept beside {}", database.display())]
    List {
        database: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the age of {}", path.display())]
    Age {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("remove {}", path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} does not hold a schema version", path.display())]
    Attempt { path: PathBuf },
    #[error("{} does not hold a rollback notice", path.display())]
    Notice {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{} holds {line:?}, which is not an image hash", path.display())]
    Manifest { path: PathBuf, line: String },
    #[error("{} does not say why a kept database could not be read", path.display())]
    Unread {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{} does not say which database was copied ahead", path.display())]
    Ahead {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

impl RetainedError {
    pub(crate) fn lost_its_source(&self) -> bool {
        match self {
            Self::Write { source, .. } => source.kind() == std::io::ErrorKind::NotFound,
            Self::List { .. }
            | Self::Age { .. }
            | Self::Remove { .. }
            | Self::Read { .. }
            | Self::Attempt { .. }
            | Self::Notice { .. }
            | Self::Manifest { .. }
            | Self::Unread { .. }
            | Self::Ahead { .. } => false,
        }
    }
}

fn sibling(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

pub(crate) fn backup(database: &Path, version: usize) -> PathBuf {
    sibling(database, &format!("schema-{version}"))
}

pub(crate) fn aside(database: &Path, found: usize, attempt: usize) -> PathBuf {
    sibling(database, &format!("rolled-back-from-{found}-{attempt}"))
}

pub(crate) fn companion(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

pub(crate) fn partial(path: &Path) -> PathBuf {
    companion(path, PARTIAL)
}

pub(crate) fn ahead(database: &Path) -> PathBuf {
    sibling(database, AHEAD)
}

fn kind_of(suffix: &str) -> Option<Kind> {
    if let Some(version) = suffix.strip_prefix("schema-") {
        return version.parse().ok().map(|version| Kind::Backup { version });
    }
    let (found, attempt) = suffix.strip_prefix("rolled-back-from-")?.split_once('-')?;
    Some(Kind::Aside {
        found: found.parse().ok()?,
        attempt: attempt.parse().ok()?,
    })
}

pub(crate) fn folder(database: &Path) -> &Path {
    database
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

enum Beside {
    Kept(Retained),
    Unfinished(PathBuf),
}

fn beside(database: &Path) -> Result<Vec<Beside>, RetainedError> {
    let listed = |source| RetainedError::List {
        database: database.to_owned(),
        source,
    };
    let name = database
        .file_name()
        .expect("invariant: the database path ends in its file name");
    let mut prefix = name.to_owned();
    prefix.push(".");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder(database)).map_err(listed)? {
        let entry = entry.map_err(listed)?;
        let file_name = entry.file_name();
        let Some(suffix) = file_name
            .as_encoded_bytes()
            .strip_prefix(prefix.as_encoded_bytes())
            .and_then(|suffix| std::str::from_utf8(suffix).ok())
        else {
            continue;
        };
        let unfinished = suffix
            .split_once(PARTIAL)
            .is_some_and(|(kept, _)| kind_of(kept).is_some());
        let one = match kind_of(suffix) {
            Some(kind) => Beside::Kept(Retained {
                kind,
                path: entry.path(),
            }),
            None if unfinished => Beside::Unfinished(entry.path()),
            None => continue,
        };
        if entry.file_type().map_err(listed)?.is_file() {
            found.push(one);
        }
    }
    Ok(found)
}

fn list(database: &Path) -> Result<Vec<Retained>, RetainedError> {
    let mut kept: Vec<Retained> = beside(database)?
        .into_iter()
        .filter_map(|one| match one {
            Beside::Kept(retained) => Some(retained),
            Beside::Unfinished(_) => None,
        })
        .collect();
    kept.sort_by_key(|retained| retained.kind);
    Ok(kept)
}

pub(crate) fn newest_backup_at_most(
    database: &Path,
    supported: usize,
) -> Result<Option<Retained>, RetainedError> {
    Ok(list(database)?
        .into_iter()
        .filter(
            |retained| matches!(retained.kind, Kind::Backup { version } if version <= supported),
        )
        .max_by_key(|retained| retained.kind))
}

fn remove_if_present(path: &Path) -> Result<(), RetainedError> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(RetainedError::Remove {
            path: path.to_owned(),
            source,
        }),
        Ok(()) => Ok(()),
    }
}

pub(crate) fn remove_companions(path: &Path) -> Result<(), RetainedError> {
    COMPANIONS
        .into_iter()
        .try_for_each(|suffix| remove_if_present(&companion(path, suffix)))
}

pub(crate) fn remove_family(path: &Path) -> Result<(), RetainedError> {
    remove_if_present(path)?;
    remove_companions(path)
}

pub(crate) fn discard(path: &Path) -> Result<(), RetainedError> {
    remove_family(path)?;
    images::forget(path)
}

#[cfg(unix)]
fn sync_folder(database: &Path) -> Result<(), RetainedError> {
    let folder = folder(database);
    std::fs::File::open(folder)
        .and_then(|folder| folder.sync_all())
        .map_err(|source| RetainedError::Write {
            path: folder.to_owned(),
            source,
        })
}

#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Windows has no folder fsync and NTFS journals renames; callers handle one signature"
)]
fn sync_folder(_database: &Path) -> Result<(), RetainedError> {
    Ok(())
}

fn write_durably(path: &Path, contents: &[u8]) -> Result<(), RetainedError> {
    let written = |source| RetainedError::Write {
        path: path.to_owned(),
        source,
    };
    let staged = partial(path);
    let mut file = std::fs::File::create(&staged).map_err(written)?;
    file.write_all(contents).map_err(written)?;
    file.sync_all().map_err(written)?;
    drop(file);
    std::fs::rename(&staged, path).map_err(written)
}

fn read_if_present(path: &Path) -> Result<Option<String>, RetainedError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(RetainedError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

pub(crate) fn attempt(database: &Path) -> Result<Option<usize>, RetainedError> {
    let path = sibling(database, ATTEMPT);
    read_if_present(&path)?
        .map(|text| {
            text.trim()
                .parse()
                .map_err(|_not_a_version| RetainedError::Attempt { path: path.clone() })
        })
        .transpose()
}

pub(crate) fn begin_attempt(database: &Path, from: usize) -> Result<(), RetainedError> {
    write_durably(&sibling(database, ATTEMPT), format!("{from}\n").as_bytes())?;
    sync_folder(database)
}

pub(crate) fn end_attempt(database: &Path) -> Result<(), RetainedError> {
    remove_if_present(&sibling(database, ATTEMPT))?;
    sync_folder(database)
}

pub(crate) fn pending_notice(database: &Path) -> Result<Option<DatabaseRollback>, RetainedError> {
    let path = sibling(database, NOTICE);
    read_if_present(&path)?
        .map(|text| {
            serde_json::from_str(&text).map_err(|source| RetainedError::Notice {
                path: path.clone(),
                source,
            })
        })
        .transpose()
}

pub(crate) fn hold_notice(database: &Path, notice: &DatabaseRollback) -> Result<(), RetainedError> {
    let text = serde_json::to_vec(notice).expect("invariant: a rollback notice encodes as JSON");
    write_durably(&sibling(database, NOTICE), &text)?;
    sync_folder(database)
}

pub(crate) fn release_notice(database: &Path) -> Result<(), RetainedError> {
    remove_if_present(&sibling(database, NOTICE))?;
    sync_folder(database)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Mark {
    bytes: u64,
    modified: SystemTime,
}

impl Mark {
    pub(crate) fn of(file: &std::fs::File) -> std::io::Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            bytes: metadata.len(),
            modified: metadata.modified()?,
        })
    }

    pub(crate) const fn bytes(self) -> u64 {
        self.bytes
    }

    pub(crate) fn is_later_than(self, other: Self) -> bool {
        self.modified > other.modified
    }
}

pub(crate) fn ahead_mark(database: &Path) -> Result<Option<Mark>, RetainedError> {
    let path = sibling(database, AHEAD_MARK);
    if !ahead(database).is_file() {
        return Ok(None);
    }
    read_if_present(&path)?
        .map(|text| {
            serde_json::from_str(&text).map_err(|source| RetainedError::Ahead {
                path: path.clone(),
                source,
            })
        })
        .transpose()
}

pub(crate) fn keep_ahead(database: &Path, copied: Mark) -> Result<(), RetainedError> {
    let copy = ahead(database);
    rename(&partial(&copy), &copy)?;
    let text = serde_json::to_vec(&copied).expect("invariant: a file's mark encodes as JSON");
    write_durably(&sibling(database, AHEAD_MARK), &text)?;
    sync_folder(database)
}

pub(crate) fn take_ahead(database: &Path, target: &Path) -> Result<(), RetainedError> {
    remove_if_present(&sibling(database, AHEAD_MARK))?;
    rename(&ahead(database), target)
}

pub(crate) fn discard_ahead(database: &Path) -> Result<(), RetainedError> {
    let copy = ahead(database);
    remove_if_present(&sibling(database, AHEAD_MARK))?;
    remove_family(&copy)?;
    remove_family(&partial(&copy))
}

fn rename(from: &Path, to: &Path) -> Result<(), RetainedError> {
    std::fs::rename(from, to).map_err(|source| RetainedError::Write {
        path: to.to_owned(),
        source,
    })
}

pub(crate) fn publish(partial: &Path, kept: &Path) -> Result<(), RetainedError> {
    images::forget(kept)?;
    remove_companions(kept)?;
    sync_folder(kept)?;
    rename(partial, kept)?;
    sync_folder(kept)
}

fn modified(path: &Path) -> Result<SystemTime, RetainedError> {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .map_err(|source| RetainedError::Age {
            path: path.to_owned(),
            source,
        })
}

fn older_than(path: &Path, limit: Duration, now: SystemTime) -> Result<bool, RetainedError> {
    Ok(match now.duration_since(modified(path)?) {
        Ok(age) => age > limit,
        Err(_written_after_now) => false,
    })
}

pub(crate) fn remove_unfinished(database: &Path) -> Result<(), RetainedError> {
    for one in beside(database)? {
        match one {
            Beside::Unfinished(path) => {
                remove_if_present(&path)?;
                tracing::info!(unfinished = %path.display(), "removed what a cut-short copy left");
            }
            Beside::Kept(_) => {}
        }
    }
    Ok(())
}

pub(crate) fn prune(database: &Path, now: SystemTime) -> Result<(), RetainedError> {
    remove_unfinished(database)?;
    let kept = list(database)?;
    let limit = Duration::from_hours(BACKUP_DAYS * 24);
    let mut backups: Vec<&Retained> = kept
        .iter()
        .filter(|retained| matches!(retained.kind, Kind::Backup { .. }))
        .collect();
    backups.reverse();
    for (rank, backup) in backups.into_iter().enumerate() {
        if rank >= BACKUPS_KEPT || older_than(&backup.path, limit, now)? {
            tracing::info!(backup = %backup.path.display(), "removed an old database backup");
            discard(&backup.path)?;
        }
    }
    let mut asides: Vec<(SystemTime, &Retained)> = Vec::new();
    for retained in kept
        .iter()
        .filter(|retained| matches!(retained.kind, Kind::Aside { .. }))
    {
        asides.push((modified(&retained.path)?, retained));
    }
    asides.sort_by(|left, right| right.0.cmp(&left.0).then(right.1.kind.cmp(&left.1.kind)));
    for (_, aside) in asides.into_iter().skip(ASIDES_KEPT) {
        tracing::info!(aside = %aside.path.display(), "removed an old set-aside database");
        discard(&aside.path)?;
    }
    sync_folder(database)
}

#[cfg(test)]
#[path = "../tests/retained/unit.rs"]
mod tests;
