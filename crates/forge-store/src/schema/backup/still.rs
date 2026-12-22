use super::clone::{CloneFile, Cloning};
use crate::BUSY_TIMEOUT;
use crate::progress::Pulse;
use crate::retained::{self, Mark, RetainedError};
use rusqlite::Connection;
use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const BYTES_PER_BEAT: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    version: usize,
    pages: i64,
    free: i64,
}

impl Shape {
    fn of(conn: &Connection) -> rusqlite::Result<Self> {
        Ok(Self {
            version: conn.pragma_query_value(None, "user_version", |row| row.get(0))?,
            pages: conn.pragma_query_value(None, "page_count", |row| row.get(0))?,
            free: conn.pragma_query_value(None, "freelist_count", |row| row.get(0))?,
        })
    }
}

impl std::fmt::Display for Shape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "schema {} in {} pages, {} of them free",
            self.version, self.pages, self.free
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CopyError {
    #[error("keep {} still while it is copied", database.display())]
    Hold {
        database: PathBuf,
        #[source]
        source: Box<rusqlite::Error>,
    },
    #[error("read {} to copy it", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("measure the free space beside {}", database.display())]
    Measure {
        database: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "the disk holding {} is full: copying it before the upgrade needs about {needed} bytes and {available} are free; free some space and start Forge again",
        database.display()
    )]
    NoSpace {
        database: PathBuf,
        needed: u64,
        available: u64,
    },
    #[error("clone {} to {}", path.display(), target.display())]
    Clone {
        path: PathBuf,
        target: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("copy {} to {}", path.display(), target.display())]
    Write {
        path: PathBuf,
        target: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("clear the place of the copy {}", copy.display())]
    Clear {
        copy: PathBuf,
        #[source]
        source: RetainedError,
    },
    #[error("bring the copy {} up to its write-ahead log", copy.display())]
    Settle {
        copy: PathBuf,
        #[source]
        source: Box<rusqlite::Error>,
    },
    #[error("the copy {} stayed in journal mode {mode}", copy.display())]
    Journal { copy: PathBuf, mode: String },
    #[error("the copy {} holds {copied}, but {} holds {stored}", copy.display(), database.display())]
    Differs {
        database: PathBuf,
        copy: PathBuf,
        stored: Shape,
        copied: Shape,
    },
}

impl CopyError {
    pub(super) fn lost_its_target(&self) -> bool {
        match self {
            Self::Write { source, .. } => source.kind() == io::ErrorKind::NotFound,
            Self::Hold { .. }
            | Self::Read { .. }
            | Self::Measure { .. }
            | Self::NoSpace { .. }
            | Self::Clone { .. }
            | Self::Clear { .. }
            | Self::Settle { .. }
            | Self::Journal { .. }
            | Self::Differs { .. } => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CopyMethod {
    Clone,
    Stream,
}

pub(super) fn create(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

pub(super) fn stream(mut source: &File, target: &Path, pulse: &mut Pulse) -> io::Result<()> {
    source.rewind()?;
    let mut target = create(target)?;
    while io::copy(&mut source.take(BYTES_PER_BEAT), &mut target)? > 0 {
        pulse.beat();
    }
    Ok(())
}

pub(super) fn sync(path: &Path) -> io::Result<()> {
    File::options().write(true).open(path)?.sync_all()
}

fn date_and_sync(path: &Path, made: SystemTime) -> io::Result<()> {
    let copy = File::options().write(true).open(path)?;
    copy.set_modified(made)?;
    copy.sync_all()
}

pub(super) fn clear(copy: &Path) -> Result<(), CopyError> {
    retained::remove_family(copy).map_err(|source| CopyError::Clear {
        copy: copy.to_owned(),
        source,
    })
}

pub(super) fn require_space(database: &Path, needed: u64) -> Result<(), CopyError> {
    let available =
        fs2::available_space(retained::folder(database)).map_err(|source| CopyError::Measure {
            database: database.to_owned(),
            source,
        })?;
    if available < needed {
        return Err(CopyError::NoSpace {
            database: database.to_owned(),
            needed,
            available,
        });
    }
    Ok(())
}

struct Placing<'a> {
    database: &'a Path,
    path: &'a Path,
    source: &'a File,
    target: &'a Path,
    needed: u64,
}

impl Placing<'_> {
    fn place(&self, clone: CloneFile, pulse: &mut Pulse) -> Result<CopyMethod, CopyError> {
        match clone(self.source, self.target).map_err(|source| CopyError::Clone {
            path: self.path.to_owned(),
            target: self.target.to_owned(),
            source,
        })? {
            Cloning::Shared => Ok(CopyMethod::Clone),
            Cloning::Refused(reason) => {
                tracing::info!(
                    path = %self.path.display(),
                    reason = %reason,
                    "this disk can't clone files, so all of the file is copied"
                );
                require_space(self.database, self.needed)?;
                stream(self.source, self.target, pulse).map_err(|source| CopyError::Write {
                    path: self.path.to_owned(),
                    target: self.target.to_owned(),
                    source,
                })?;
                Ok(CopyMethod::Stream)
            }
        }
    }
}

#[derive(Debug)]
enum Journal {
    Rollback,
    WriteAhead { path: PathBuf, log: Option<File> },
}

#[derive(Debug)]
pub(super) struct Still {
    _writers_wait: Connection,
    main: File,
    journal: Journal,
    database: PathBuf,
    shape: Shape,
}

impl Still {
    pub(super) fn hold(database: &Path) -> Result<Self, CopyError> {
        let held = |source| CopyError::Hold {
            database: database.to_owned(),
            source: Box::new(source),
        };
        let main = File::open(database).map_err(|source| CopyError::Read {
            path: database.to_owned(),
            source,
        })?;
        let conn = Connection::open(database).map_err(held)?;
        conn.busy_timeout(BUSY_TIMEOUT).map_err(held)?;
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .map_err(held)?;
        let journal = if mode.eq_ignore_ascii_case("wal") {
            conn.execute_batch(include_str!("../../sql/backup/hold_writers.sql"))
                .map_err(held)?;
            let path = retained::companion(database, "-wal");
            let log = match File::open(&path) {
                Ok(log) => Some(log),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(source) => return Err(CopyError::Read { path, source }),
            };
            Journal::WriteAhead { path, log }
        } else {
            conn.execute_batch(include_str!("../../sql/backup/hold_snapshot.sql"))
                .map_err(held)?;
            Journal::Rollback
        };
        let shape = Shape::of(&conn).map_err(held)?;
        Ok(Self {
            _writers_wait: conn,
            main,
            journal,
            database: database.to_owned(),
            shape,
        })
    }

    pub(super) fn mark(&self) -> Result<Mark, CopyError> {
        Mark::of(&self.main).map_err(|source| CopyError::Read {
            path: self.database.clone(),
            source,
        })
    }

    fn log(&self) -> Result<Option<(&Path, &File, u64)>, CopyError> {
        let Journal::WriteAhead {
            path,
            log: Some(log),
        } = &self.journal
        else {
            return Ok(None);
        };
        let bytes = log
            .metadata()
            .map_err(|source| CopyError::Read {
                path: path.clone(),
                source,
            })?
            .len();
        Ok((bytes > 0).then_some((path, log, bytes)))
    }

    pub(super) fn copy_to(
        &self,
        target: &Path,
        clone: CloneFile,
        pulse: &mut Pulse,
    ) -> Result<CopyMethod, CopyError> {
        clear(target)?;
        let log = self.log()?.map_or(0, |(_, _, bytes)| bytes);
        let method = Placing {
            database: &self.database,
            path: &self.database,
            source: &self.main,
            target,
            needed: self.mark()?.bytes() + 2 * log,
        }
        .place(clone, pulse)?;
        self.settle(target, clone, pulse)?;
        Ok(method)
    }

    pub(super) fn settle(
        &self,
        copy: &Path,
        clone: CloneFile,
        pulse: &mut Pulse,
    ) -> Result<(), CopyError> {
        if let Some((path, log, bytes)) = self.log()? {
            require_space(&self.database, 2 * bytes)?;
            Placing {
                database: &self.database,
                path,
                source: log,
                target: &retained::companion(copy, "-wal"),
                needed: 2 * bytes,
            }
            .place(clone, pulse)?;
        }
        let settling = |source| CopyError::Settle {
            copy: copy.to_owned(),
            source: Box::new(source),
        };
        let conn = Connection::open(copy).map_err(settling)?;
        let mode: String = conn
            .pragma_update_and_check(None, "journal_mode", "DELETE", |row| row.get(0))
            .map_err(settling)?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(CopyError::Journal {
                copy: copy.to_owned(),
                mode,
            });
        }
        let copied = Shape::of(&conn).map_err(settling)?;
        conn.close().map_err(|(_, source)| settling(source))?;
        if copied != self.shape {
            return Err(CopyError::Differs {
                database: self.database.clone(),
                copy: copy.to_owned(),
                stored: self.shape,
                copied,
            });
        }
        date_and_sync(copy, SystemTime::now()).map_err(|source| CopyError::Write {
            path: self.database.clone(),
            target: copy.to_owned(),
            source,
        })
    }
}
