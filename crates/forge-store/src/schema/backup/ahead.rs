use super::clone::{self, CloneFile, Cloning};
use super::still::{self, CopyError, Still};
use crate::BUSY_TIMEOUT;
use crate::progress::{Progress, Pulse, Step};
use crate::retained::{self, Mark, RetainedError};
use rusqlite::{Connection, TransactionBehavior};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SETTLES_WITHIN: Duration = Duration::from_secs(20);
const SETTLE_RETRY: Duration = Duration::from_millis(20);
const WRITERS_WAIT_AT_MOST: Duration = BUSY_TIMEOUT
    .checked_div(2)
    .expect("invariant: half of how long a writer waits for the lock");

#[derive(Debug, thiserror::Error)]
pub enum CopyAheadError {
    #[error("hold {} while the running Forge keeps writing to it", database.display())]
    Hold {
        database: PathBuf,
        #[source]
        source: Box<rusqlite::Error>,
    },
    #[error("{} uses journal mode {mode}, so it can't be copied while Forge runs", database.display())]
    NotLogged { database: PathBuf, mode: String },
    #[error("the write-ahead log of {} never settled within {} s because of {delay}", database.display(), waited.as_secs())]
    Unsettled {
        database: PathBuf,
        waited: Duration,
        delay: Delay,
    },
    #[error("copy {} while Forge runs", database.display())]
    Copy {
        database: PathBuf,
        #[source]
        source: Box<CopyError>,
    },
    #[error("{} changed while it was copied", database.display())]
    Changed { database: PathBuf },
    #[error("{} was written too recently for its copy to prove later writes", database.display())]
    TooRecent { database: PathBuf },
    #[error("keep the copy made ahead of the upgrade of {}", database.display())]
    Keep {
        database: PathBuf,
        #[source]
        source: RetainedError,
    },
}

impl CopyAheadError {
    #[must_use]
    pub fn is_bad_timing(&self) -> bool {
        match self {
            Self::NotLogged { .. }
            | Self::Unsettled { .. }
            | Self::Changed { .. }
            | Self::TooRecent { .. } => true,
            Self::Hold { source, .. } => is_busy(source),
            Self::Copy { source, .. } => source.lost_its_target(),
            Self::Keep { source, .. } => source.lost_its_source(),
        }
    }
}

#[derive(Debug)]
pub enum CopiedAhead {
    Unneeded,
    Held(HeldCopy),
}

#[derive(Debug)]
pub struct HeldCopy {
    _checkpoints_wait: Connection,
    main: File,
    database: PathBuf,
}

impl Drop for HeldCopy {
    fn drop(&mut self) {
        if let Err(error) = retained::discard_ahead(&self.database) {
            tracing::warn!(
                database = %self.database.display(),
                error = %diagnostics::chain(&error),
                "remove the copy made ahead of an upgrade"
            );
        }
    }
}

fn connect(database: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(database)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(conn)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Folding {
    Complete,
    AnotherCheckpointRuns,
    ReaderNeedsOlderPages,
}

fn fold_log_in(conn: &Connection) -> rusqlite::Result<Folding> {
    conn.query_row(include_str!("../../sql/wal/checkpoint.sql"), [], |row| {
        let (busy, logged, folded): (i64, i64, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        Ok(if busy != 0 {
            Folding::AnotherCheckpointRuns
        } else if folded < logged {
            Folding::ReaderNeedsOlderPages
        } else {
            Folding::Complete
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delay {
    AnotherCheckpoint,
    LongReader,
    BusyWriters,
}

impl std::fmt::Display for Delay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::AnotherCheckpoint => "another checkpoint",
            Self::LongReader => "a reader of older pages",
            Self::BusyWriters => "other writers",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Round {
    Held,
    Lost(Delay),
}

fn is_busy(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
}

fn hold_in_one_round(
    reader: &Connection,
    writer: &mut Connection,
    pause: &mut impl FnMut(Delay),
) -> rusqlite::Result<Round> {
    fold_log_in(reader)?;
    let writers_wait = match writer.transaction_with_behavior(TransactionBehavior::Immediate) {
        Ok(writers_wait) => writers_wait,
        Err(error) if is_busy(&error) => return Ok(Round::Lost(Delay::BusyWriters)),
        Err(error) => return Err(error),
    };
    let since = Instant::now();
    let round = loop {
        match fold_log_in(reader)? {
            Folding::Complete => {
                reader.execute_batch(include_str!("../../sql/backup/hold_snapshot.sql"))?;
                reader.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
                break Round::Held;
            }
            Folding::ReaderNeedsOlderPages => break Round::Lost(Delay::LongReader),
            Folding::AnotherCheckpointRuns if since.elapsed() >= WRITERS_WAIT_AT_MOST => {
                break Round::Lost(Delay::AnotherCheckpoint);
            }
            Folding::AnotherCheckpointRuns => pause(Delay::AnotherCheckpoint),
        }
    };
    writers_wait.rollback()?;
    Ok(round)
}

fn hold_checkpoints(database: &Path) -> Result<Connection, CopyAheadError> {
    hold_checkpoints_pausing(database, |_delay| std::thread::sleep(SETTLE_RETRY))
}

pub(super) fn hold_checkpoints_pausing(
    database: &Path,
    mut pause: impl FnMut(Delay),
) -> Result<Connection, CopyAheadError> {
    let held = |source| CopyAheadError::Hold {
        database: database.to_owned(),
        source: Box::new(source),
    };
    let reader = connect(database).map_err(held)?;
    let mode: String = reader
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .map_err(held)?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(CopyAheadError::NotLogged {
            database: database.to_owned(),
            mode,
        });
    }
    let mut writer = connect(database).map_err(held)?;
    let started = Instant::now();
    loop {
        let delay = match hold_in_one_round(&reader, &mut writer, &mut pause).map_err(held)? {
            Round::Held => return Ok(reader),
            Round::Lost(delay) => delay,
        };
        let waited = started.elapsed();
        if waited >= SETTLES_WITHIN {
            return Err(CopyAheadError::Unsettled {
                database: database.to_owned(),
                waited,
                delay,
            });
        }
        pause(delay);
    }
}

pub(crate) fn copy_ahead(
    database: &Path,
    version: usize,
    pace: &Progress,
) -> Result<CopiedAhead, CopyAheadError> {
    copy_ahead_with(database, version, clone::clone_file, pace)
}

pub(super) fn copy_ahead_with(
    database: &Path,
    version: usize,
    clone: CloneFile,
    pace: &Progress,
) -> Result<CopiedAhead, CopyAheadError> {
    let copying = |source| CopyAheadError::Copy {
        database: database.to_owned(),
        source: Box::new(source),
    };
    let keeping = |source| CopyAheadError::Keep {
        database: database.to_owned(),
        source,
    };
    let reading = |source| {
        copying(CopyError::Read {
            path: database.to_owned(),
            source,
        })
    };
    let partial = retained::partial(&retained::ahead(database));
    let writing = |source| {
        copying(CopyError::Write {
            path: database.to_owned(),
            target: partial.clone(),
            source,
        })
    };
    retained::discard_ahead(database).map_err(keeping)?;
    let main = File::open(database).map_err(reading)?;
    match clone(&main, &partial).map_err(|source| {
        copying(CopyError::Clone {
            path: database.to_owned(),
            target: partial.clone(),
            source,
        })
    })? {
        Cloning::Shared => {
            retained::discard_ahead(database).map_err(keeping)?;
            return Ok(CopiedAhead::Unneeded);
        }
        Cloning::Refused(reason) => tracing::info!(
            database = %database.display(),
            reason = %reason,
            "this disk can't clone files; copying the database while Forge runs"
        ),
    }
    let held = HeldCopy {
        _checkpoints_wait: hold_checkpoints(database)?,
        main,
        database: database.to_owned(),
    };
    let before = Mark::of(&held.main).map_err(reading)?;
    still::require_space(database, before.bytes()).map_err(copying)?;
    let mut pulse = Pulse::start(Step::CopyAhead { version }, pace);
    still::stream(&held.main, &partial, &mut pulse).map_err(writing)?;
    still::sync(&partial).map_err(writing)?;
    if Mark::of(&held.main).map_err(reading)? != before {
        return Err(CopyAheadError::Changed {
            database: database.to_owned(),
        });
    }
    let copied = File::open(&partial)
        .and_then(|copy| Mark::of(&copy))
        .map_err(writing)?;
    if !copied.is_later_than(before) {
        return Err(CopyAheadError::TooRecent {
            database: database.to_owned(),
        });
    }
    retained::keep_ahead(database, before).map_err(keeping)?;
    Ok(CopiedAhead::Held(held))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Taken {
    Settled,
    Nothing,
}

pub(super) fn take(
    still: &Still,
    database: &Path,
    target: &Path,
    clone: CloneFile,
    pulse: &mut Pulse,
) -> Result<Taken, CopyError> {
    let discarded = |source| CopyError::Clear {
        copy: retained::ahead(database),
        source,
    };
    let copied = match retained::ahead_mark(database) {
        Ok(Some(copied)) => copied,
        Ok(None) => return Ok(Taken::Nothing),
        Err(error) => {
            tracing::warn!(
                error = %diagnostics::chain(&error),
                "the copy made ahead of the upgrade can't be used; copying the database again"
            );
            retained::discard_ahead(database).map_err(discarded)?;
            return Ok(Taken::Nothing);
        }
    };
    if copied != still.mark()? {
        tracing::info!(
            database = %database.display(),
            "the database changed since it was copied ahead of the upgrade; copying it again"
        );
        retained::discard_ahead(database).map_err(discarded)?;
        return Ok(Taken::Nothing);
    }
    still::clear(target)?;
    retained::take_ahead(database, target).map_err(discarded)?;
    match still.settle(target, clone, pulse) {
        Ok(()) => Ok(Taken::Settled),
        Err(error @ (CopyError::Differs { .. } | CopyError::Settle { .. })) => {
            tracing::warn!(
                error = %diagnostics::chain(&error),
                "the copy made ahead of the upgrade doesn't match; copying the database again"
            );
            Ok(Taken::Nothing)
        }
        Err(error) => Err(error),
    }
}
