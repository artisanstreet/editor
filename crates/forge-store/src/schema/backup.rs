mod ahead;
mod clone;
mod still;

pub(crate) use ahead::copy_ahead;
pub use ahead::{CopiedAhead, CopyAheadError, Delay, HeldCopy};
pub use still::{CopyError, Shape};

use crate::DataLock;
use crate::progress::{Progress, Pulse, Step};
use crate::retained::{self, RetainedError};
use artisan_api::{DatabaseRollback, Timestamp};
use clone::CloneFile;
use rusqlite::Connection;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use still::{CopyMethod, Still};

#[cfg(test)]
#[path = "../../tests/schema/backup.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/schema/safeguarded.rs"]
pub(crate) mod safeguarded;

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("copy schema {version} to the backup {}", backup.display())]
    Copy {
        version: usize,
        backup: PathBuf,
        #[source]
        source: Box<CopyError>,
    },
    #[error("publish the schema {version} backup {}", backup.display())]
    Publish {
        version: usize,
        backup: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("record that the upgrade from schema {from} started")]
    Begin {
        from: usize,
        #[source]
        source: RetainedError,
    },
    #[error("read whether an earlier upgrade of {} was interrupted", database.display())]
    Attempt {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum FinishUpgradeError {
    #[error("record that the upgrade of {} finished", database.display())]
    End {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("remove the old backups beside {}", database.display())]
    Prune {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("remove the copy made ahead of the upgrade of {}", database.display())]
    Ahead {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum RollbackError {
    #[error("open {} to read its schema", database.display())]
    Open {
        database: PathBuf,
        #[source]
        source: Box<rusqlite::Error>,
    },
    #[error("list the backups beside {}", database.display())]
    Backups {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error(
        "{} uses schema {found}, newer than {supported}, and there is no backup at schema {supported} or older beside it to go back to",
        database.display()
    )]
    NoBackup {
        database: PathBuf,
        found: usize,
        supported: usize,
    },
    #[error("set aside schema {found} of {} as {}", database.display(), aside.display())]
    SetAside {
        database: PathBuf,
        found: usize,
        aside: PathBuf,
        #[source]
        source: Box<CopyError>,
    },
    #[error("bring {} up to its write-ahead log before replacing it", database.display())]
    Fold {
        database: PathBuf,
        #[source]
        source: Box<rusqlite::Error>,
    },
    #[error("another program is using {}, so it can't be replaced; close it and start Forge again", database.display())]
    InUse { database: PathBuf },
    #[error("keep the set-aside schema {found} database {}", aside.display())]
    KeepAside {
        found: usize,
        aside: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("remember the rollback of {} until Forge reports it", database.display())]
    Notice {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("restore {} over {}", backup.display(), database.display())]
    Restore {
        database: PathBuf,
        backup: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("finish restoring {} over {}", backup.display(), database.display())]
    Settle {
        database: PathBuf,
        backup: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("remove {} so the previous Forge starts without it", database.display())]
    Clear {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("finish removing {} for the previous Forge", database.display())]
    SettleClear {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Cleared {
    Nothing,
    SetAside { found: usize, aside: PathBuf },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Rollback {
    Current,
    Restored {
        found: usize,
        restored: usize,
        aside: PathBuf,
    },
}

fn file_database(conn: &Connection) -> Option<PathBuf> {
    conn.path()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

#[derive(Debug)]
enum Kept {
    NothingStored,
    Backup(PathBuf),
}

#[derive(Debug)]
pub(crate) struct Permit<'lock> {
    from: usize,
    kept: Kept,
    lock: PhantomData<&'lock DataLock>,
}

impl Permit<'_> {
    const fn of(from: usize, kept: Kept) -> Self {
        Self {
            from,
            kept,
            lock: PhantomData,
        }
    }

    pub(super) const fn from(&self) -> usize {
        self.from
    }
}

impl std::fmt::Display for Permit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.kept {
            Kept::NothingStored => f.write_str("nothing was stored before"),
            Kept::Backup(backup) => write!(f, "{} is the way back", backup.display()),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Upgrading<'lock> {
    Unneeded,
    Allowed(Permit<'lock>),
}

pub(super) fn stored_version(database: &Path) -> rusqlite::Result<usize> {
    let conn = Connection::open(database)?;
    conn.busy_timeout(crate::BUSY_TIMEOUT)?;
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
}

pub(super) fn create(database: &Path) -> Result<Permit<'static>, BackupError> {
    begin(database, 0)?;
    Ok(Permit::of(0, Kept::NothingStored))
}

fn begin(database: &Path, from: usize) -> Result<(), BackupError> {
    retained::begin_attempt(database, from).map_err(|source| BackupError::Begin { from, source })
}

pub(super) fn safeguard<'lock>(
    lock: &'lock DataLock,
    database: &Path,
    version: usize,
    pace: &Progress,
) -> Result<Permit<'lock>, BackupError> {
    safeguard_with(lock, database, version, clone::clone_file, pace)
}

fn safeguard_with<'lock>(
    lock: &'lock DataLock,
    database: &Path,
    version: usize,
    clone: CloneFile,
    pace: &Progress,
) -> Result<Permit<'lock>, BackupError> {
    assert_eq!(
        database.parent(),
        Some(lock.dir()),
        "invariant: the held data folder is the one the database is in"
    );
    let resumable = retained::attempt(database).map_err(|source| BackupError::Attempt {
        database: database.to_owned(),
        source,
    })?;
    match resumable {
        Some(0) => {
            tracing::info!(
                at = version,
                "resuming the interrupted creation of the database"
            );
            return Ok(Permit::of(version, Kept::NothingStored));
        }
        Some(from) if from < version && retained::backup(database, from).is_file() => {
            tracing::info!(
                from,
                at = version,
                "resuming the interrupted upgrade; the schema {from} backup stays the one to go back to"
            );
            return Ok(Permit::of(
                version,
                Kept::Backup(retained::backup(database, from)),
            ));
        }
        Some(_) | None => {}
    }
    let backup = back_up(database, version, clone, pace)?;
    begin(database, version)?;
    Ok(Permit::of(version, Kept::Backup(backup)))
}

struct Unpublished<'a>(&'a Path);

impl Drop for Unpublished<'_> {
    fn drop(&mut self) {
        if let Err(error) = retained::remove_family(self.0) {
            tracing::warn!(
                partial = %self.0.display(),
                error = %diagnostics::chain(&error),
                "remove a database copy that was never published"
            );
        }
    }
}

fn back_up(
    database: &Path,
    version: usize,
    clone: CloneFile,
    pace: &Progress,
) -> Result<PathBuf, BackupError> {
    let backup = retained::backup(database, version);
    let partial = retained::partial(&backup);
    let copying = |source| BackupError::Copy {
        version,
        backup: backup.clone(),
        source: Box::new(source),
    };
    if partial.exists() {
        tracing::info!(
            version,
            partial = %partial.display(),
            "an earlier backup of schema {version} was cut short and can't be trusted; backing up again from the start"
        );
    }
    let _unpublished = Unpublished(&partial);
    let mut pulse = Pulse::start(Step::Backup { version }, pace);
    let still = Still::hold(database).map_err(copying)?;
    match ahead::take(&still, database, &partial, clone, &mut pulse).map_err(copying)? {
        ahead::Taken::Settled => tracing::info!(
            version,
            "backed the database up from the copy made while the previous Forge ran"
        ),
        ahead::Taken::Nothing => match still
            .copy_to(&partial, clone, &mut pulse)
            .map_err(copying)?
        {
            CopyMethod::Clone => tracing::info!(version, "backed the database up as a clone"),
            CopyMethod::Stream => tracing::info!(version, "backed the database up in full"),
        },
    }
    drop(still);
    retained::publish(&partial, &backup).map_err(|source| BackupError::Publish {
        version,
        backup: backup.clone(),
        source,
    })?;
    Ok(backup)
}

pub(super) fn after_migrating(
    conn: &Connection,
    now: SystemTime,
) -> Result<(), FinishUpgradeError> {
    let Some(database) = file_database(conn) else {
        return Ok(());
    };
    retained::end_attempt(&database).map_err(|source| FinishUpgradeError::End {
        database: database.clone(),
        source,
    })?;
    retained::discard_ahead(&database).map_err(|source| FinishUpgradeError::Ahead {
        database: database.clone(),
        source,
    })?;
    retained::prune(&database, now).map_err(|source| FinishUpgradeError::Prune {
        database: database.clone(),
        source,
    })
}

fn give_back_what_cut_short_copies_took(database: &Path) {
    if let Err(error) = retained::remove_unfinished(database) {
        tracing::warn!(
            database = %database.display(),
            error = %diagnostics::chain(&error),
            "remove what a cut-short copy left"
        );
    }
}

fn fold_log(database: &Path) -> Result<(), RollbackError> {
    let folding = |source| RollbackError::Fold {
        database: database.to_owned(),
        source: Box::new(source),
    };
    let conn = Connection::open(database).map_err(folding)?;
    conn.busy_timeout(crate::BUSY_TIMEOUT).map_err(folding)?;
    let busy: i64 = conn
        .query_row(include_str!("../sql/backup/checkpoint.sql"), [], |row| {
            row.get(0)
        })
        .map_err(folding)?;
    conn.close().map_err(|(_, source)| folding(source))?;
    if busy == 0 {
        Ok(())
    } else {
        Err(RollbackError::InUse {
            database: database.to_owned(),
        })
    }
}

pub(crate) fn roll_back(
    database: &Path,
    supported: usize,
    at: Timestamp,
    pace: &Progress,
) -> Result<Rollback, RollbackError> {
    give_back_what_cut_short_copies_took(database);
    if !database.is_file() {
        return Ok(Rollback::Current);
    }
    let found = stored_version(database).map_err(|source| RollbackError::Open {
        database: database.to_owned(),
        source: Box::new(source),
    })?;
    if found <= supported {
        return Ok(Rollback::Current);
    }
    let backup = retained::newest_backup_at_most(database, supported)
        .map_err(|source| RollbackError::Backups {
            database: database.to_owned(),
            source,
        })?
        .ok_or_else(|| RollbackError::NoBackup {
            database: database.to_owned(),
            found,
            supported,
        })?;
    let restored = match backup.kind {
        retained::Kind::Backup { version } => version,
        retained::Kind::Aside { .. } => unreachable!("invariant: only backups are restored"),
    };
    let aside = noticed_aside(database, found, restored, at, pace)?;
    fold_log(database)?;
    let settle = |source| RollbackError::Settle {
        database: database.to_owned(),
        backup: backup.path.clone(),
        source,
    };
    retained::remove_companions(database).map_err(settle)?;
    std::fs::rename(&backup.path, database).map_err(|source| RollbackError::Restore {
        database: database.to_owned(),
        backup: backup.path.clone(),
        source,
    })?;
    retained::discard(&backup.path).map_err(settle)?;
    retained::end_attempt(database).map_err(settle)?;
    Ok(Rollback::Restored {
        found,
        restored,
        aside,
    })
}

pub(crate) fn clear(
    database: &Path,
    at: Timestamp,
    pace: &Progress,
) -> Result<Cleared, RollbackError> {
    give_back_what_cut_short_copies_took(database);
    if !database.is_file() {
        return Ok(Cleared::Nothing);
    }
    let found = stored_version(database).map_err(|source| RollbackError::Open {
        database: database.to_owned(),
        source: Box::new(source),
    })?;
    if found == 0 {
        return Ok(Cleared::Nothing);
    }
    let aside = noticed_aside(database, found, 0, at, pace)?;
    fold_log(database)?;
    let clearing = |source| RollbackError::Clear {
        database: database.to_owned(),
        source,
    };
    retained::remove_companions(database).map_err(clearing)?;
    retained::remove_family(database).map_err(clearing)?;
    retained::end_attempt(database).map_err(|source| RollbackError::SettleClear {
        database: database.to_owned(),
        source,
    })?;
    Ok(Cleared::SetAside { found, aside })
}

fn noticed_aside(
    database: &Path,
    found: usize,
    restored: usize,
    at: Timestamp,
    pace: &Progress,
) -> Result<PathBuf, RollbackError> {
    let pending = retained::pending_notice(database).map_err(|source| RollbackError::Notice {
        database: database.to_owned(),
        source,
    })?;
    match pending {
        Some(notice)
            if usize::try_from(notice.found).is_ok_and(|noted| noted == found)
                && Path::new(&notice.set_aside).is_file() =>
        {
            Ok(PathBuf::from(notice.set_aside))
        }
        Some(_) | None => {
            let aside = set_aside(database, found, pace)?;
            let notice = DatabaseRollback {
                found: u32::try_from(found).expect("invariant: schema versions fit in u32"),
                restored: u32::try_from(restored).expect("invariant: schema versions fit in u32"),
                set_aside: aside.display().to_string(),
                at,
            };
            retained::hold_notice(database, &notice).map_err(|source| RollbackError::Notice {
                database: database.to_owned(),
                source,
            })?;
            Ok(aside)
        }
    }
}

fn set_aside(database: &Path, found: usize, pace: &Progress) -> Result<PathBuf, RollbackError> {
    let aside = (0..usize::MAX)
        .map(|attempt| retained::aside(database, found, attempt))
        .find(|aside| !aside.exists())
        .expect("invariant: some rolled-back name is free");
    let partial = retained::partial(&aside);
    let setting = |source| RollbackError::SetAside {
        database: database.to_owned(),
        found,
        aside: aside.clone(),
        source: Box::new(source),
    };
    let _unpublished = Unpublished(&partial);
    let mut pulse = Pulse::start(Step::SetAside { found }, pace);
    let still = Still::hold(database).map_err(setting)?;
    still
        .copy_to(&partial, clone::clone_file, &mut pulse)
        .map_err(setting)?;
    drop(still);
    retained::publish(&partial, &aside).map_err(|source| RollbackError::KeepAside {
        found,
        aside: aside.clone(),
        source,
    })?;
    Ok(aside)
}
