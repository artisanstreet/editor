use super::{MigrationFailure, Result};
use rusqlite::Connection;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Need {
    pub(super) database: u64,
    pub(super) sorting: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum SpaceError {
    #[error("measure the free space in {}", folder.display())]
    Measure {
        folder: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "the disk holding {} is full: this upgrade needs about {needed} bytes and {available} are free; free some space and start Forge again",
        folder.display()
    )]
    NoSpace {
        folder: PathBuf,
        needed: u64,
        available: u64,
    },
}

fn sorting_folder() -> PathBuf {
    #[cfg(unix)]
    {
        ["SQLITE_TMPDIR", "TMPDIR"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .chain(["/var/tmp", "/usr/tmp", "/tmp"].map(PathBuf::from))
            .find(|folder| folder.is_dir())
            .unwrap_or_else(|| PathBuf::from("."))
    }
    #[cfg(not(unix))]
    std::env::temp_dir()
}

fn measured(folder: &Path) -> impl FnOnce(std::io::Error) -> SpaceError {
    let folder = folder.to_owned();
    move |source| SpaceError::Measure { folder, source }
}

#[cfg(unix)]
fn same_disk(one: &Path, other: &Path) -> Result<bool, SpaceError> {
    use std::os::unix::fs::MetadataExt as _;
    let disk = |folder: &Path| {
        std::fs::metadata(folder)
            .map(|folder| folder.dev())
            .map_err(measured(folder))
    };
    Ok(disk(one)? == disk(other)?)
}

#[cfg(not(unix))]
fn same_disk(one: &Path, other: &Path) -> Result<bool, SpaceError> {
    let disk = |folder: &Path| {
        std::fs::canonicalize(folder)
            .map(|folder| {
                folder
                    .components()
                    .next()
                    .map(|disk| disk.as_os_str().to_ascii_lowercase())
            })
            .map_err(measured(folder))
    };
    Ok(disk(one)? == disk(other)?)
}

pub(crate) fn available(folder: &Path) -> Result<u64, SpaceError> {
    fs2::available_space(folder).map_err(measured(folder))
}

fn require_in(folder: &Path, needed: u64, available: u64) -> Result<(), SpaceError> {
    if available < needed {
        return Err(SpaceError::NoSpace {
            folder: folder.to_owned(),
            needed,
            available,
        });
    }
    Ok(())
}

pub(super) fn require_with(
    database: &Path,
    sorting: &Path,
    need: Need,
    same_disk: bool,
    available: impl Fn(&Path) -> Result<u64, SpaceError>,
) -> Result<(), SpaceError> {
    if same_disk {
        return require_in(database, need.database + need.sorting, available(database)?);
    }
    require_in(database, need.database, available(database)?)?;
    require_in(sorting, need.sorting, available(sorting)?)
}

pub(super) fn require(conn: &Connection, need: Need) -> Result<()> {
    let Some(path) = conn.path().filter(|path| !path.is_empty()) else {
        return Ok(());
    };
    let database = crate::retained::folder(Path::new(path)).to_owned();
    let sorting = sorting_folder();
    same_disk(&database, &sorting)
        .and_then(|same| require_with(&database, &sorting, need, same, available))
        .map_err(MigrationFailure::Space)
}

#[cfg(test)]
#[path = "../../tests/schema/space.rs"]
mod tests;
