use crate::Paths;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("read legacy files from {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("migrate {} to {}", from.display(), to.display())]
    Copy {
        from: PathBuf,
        to: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("migrate {} to {}: expected a regular file or directory", from.display(), to.display())]
    Unsupported { from: PathBuf, to: PathBuf },
}

impl Paths {
    pub fn config_file(&self, name: &str) -> Result<PathBuf, MigrationError> {
        let destination = self.config().join(name);
        if self.uses_xdg() {
            migrate(&self.data().join(name), &destination)?;
        }
        Ok(destination)
    }

    pub fn migrate_diagnostics(&self) -> Result<(), MigrationError> {
        if !self.uses_xdg() {
            return Ok(());
        }
        for entry in entries(self.data())? {
            let entry = entry.map_err(read_error(self.data()))?;
            let name = entry.file_name();
            let name_text = name.to_string_lossy();
            if matches!(
                name_text.as_ref(),
                "logs" | "traces" | "crashes" | "forge.log" | "dhat-heap.json"
            ) || name_text
                .strip_prefix("forge.log.")
                .is_some_and(|suffix| suffix.parse::<u32>().is_ok())
                || name_text.starts_with("dhat-heap-") && name_text.ends_with(".json")
            {
                migrate(&entry.path(), &self.state().join(name))?;
            }
        }
        Ok(())
    }
}

pub(crate) fn migrate(from: &Path, to: &Path) -> Result<(), MigrationError> {
    if from == to {
        return Ok(());
    }
    let name = to
        .file_name()
        .expect("invariant: each file migrated from the data directory has a name");
    let mut marker = std::ffi::OsString::from(".xdg-migrated-");
    marker.push(name);
    let marker = to.with_file_name(marker);
    if metadata(&marker)?.is_some() {
        return Ok(());
    }
    if let Some(info) = metadata(from)? {
        copy(from, to, &info)?;
        publish(from, &marker, |_| Ok(()))?;
    }
    Ok(())
}

pub(crate) fn migrate_location(from: &Path, to: &Path) -> Result<(), MigrationError> {
    if from != to
        && let Some(info) = metadata(from)?
    {
        copy(from, to, &info)?;
    }
    Ok(())
}

fn copy(from: &Path, to: &Path, info: &fs::Metadata) -> Result<(), MigrationError> {
    match (info.is_file(), info.is_dir(), metadata(to)?) {
        (true, _, None) => {
            let input = fs::File::open(from).map_err(read_error(from))?;
            publish(from, to, |output| io::copy(&mut &input, output).map(drop))
        }
        (_, true, destination) if destination.as_ref().is_none_or(fs::Metadata::is_dir) => {
            create_folder(from, to)?;
            for entry in entries(from)? {
                let entry = entry.map_err(read_error(from))?;
                let path = entry.path();
                if path.extension().is_none_or(|extension| extension != "lock")
                    && let Some(info) = metadata(&path)?
                {
                    copy(&path, &to.join(entry.file_name()), &info)?;
                }
            }
            Ok(())
        }
        (_, _, Some(_)) => Ok(()),
        #[cfg(unix)]
        (_, _, None) if info.is_symlink() => copy_link(from, to),
        _ => Err(MigrationError::Unsupported {
            from: from.to_owned(),
            to: to.to_owned(),
        }),
    }
}

#[cfg(unix)]
fn copy_link(from: &Path, to: &Path) -> Result<(), MigrationError> {
    let target = fs::read_link(from).map_err(read_error(from))?;
    let old_parent = from
        .parent()
        .expect("invariant: the legacy entry has a parent directory");
    let new_parent = to
        .parent()
        .expect("invariant: the migrated entry has a parent directory");
    let target = old_parent.join(target);
    create_folder(from, new_parent)?;
    let failed = copy_error(from, to);
    let link = tempfile::Builder::new()
        .prefix(".xdg-link-")
        .make_in(new_parent, |draft| {
            std::os::unix::fs::symlink(&target, draft)
        })
        .map_err(&failed)?;
    match link.persist_noclobber(to) {
        Ok(()) => Ok(()),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(failed(error.error)),
    }
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>, MigrationError> {
    match path.symlink_metadata() {
        Ok(info) => Ok(Some(info)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(read_error(path)(source)),
    }
}

fn entries(path: &Path) -> Result<impl Iterator<Item = io::Result<fs::DirEntry>>, MigrationError> {
    let dir = match fs::read_dir(path) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(source) => return Err(read_error(path)(source)),
    };
    Ok(dir.into_iter().flatten())
}

fn create_folder(from: &Path, to: &Path) -> Result<(), MigrationError> {
    crate::private::create_directories(to).map_err(copy_error(from, to))
}

fn publish(
    from: &Path,
    to: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> Result<(), MigrationError> {
    let folder = to
        .parent()
        .expect("invariant: the migrated file is inside a directory");
    create_folder(from, folder)?;
    let failed = copy_error(from, to);
    let mut temp = tempfile::NamedTempFile::new_in(folder).map_err(&failed)?;
    write(temp.as_file_mut()).map_err(&failed)?;
    temp.as_file().sync_all().map_err(&failed)?;
    match temp.persist_noclobber(to) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(failed(error.error)),
    }
}

fn read_error(path: &Path) -> impl FnOnce(io::Error) -> MigrationError + '_ {
    |source| MigrationError::Read {
        path: path.to_owned(),
        source,
    }
}

fn copy_error<'a>(from: &'a Path, to: &'a Path) -> impl Fn(io::Error) -> MigrationError + 'a {
    |source| MigrationError::Copy {
        from: from.to_owned(),
        to: to.to_owned(),
        source,
    }
}

#[cfg(test)]
#[path = "../tests/migration/unit.rs"]
mod tests;
