use super::places;
use crate::broker::admission::{Digest, digest};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

const PROGRAMS: [&str; 4] = [
    places::SERVICE_PROGRAM,
    places::HELPER_PROGRAM,
    places::COMPUTER_PROGRAM,
    places::FORGE_PROGRAM,
];

#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error("read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{name} is not a plain path inside the delivered folder")]
    Outside { name: PathBuf },
    #[error("{name} is a link, and a delivery holds only files and folders")]
    Link { name: PathBuf },
    #[error("{name} was delivered without a digest")]
    Extra { name: PathBuf },
    #[error("{name} is missing from the delivery")]
    Missing { name: PathBuf },
    #[error("{name} differs from its digest")]
    Different { name: PathBuf },
}

fn plain(name: &Path) -> bool {
    let mut parts = name.components().peekable();
    parts.peek().is_some()
        && parts.all(|part| match part {
            Component::Normal(part) => !part.to_string_lossy().contains(':'),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => false,
        })
}

fn read_failed(path: &Path) -> impl FnOnce(std::io::Error) -> DeliveryError {
    let path = path.to_owned();
    move |source| DeliveryError::Read { path, source }
}

fn delivered(folder: &Path) -> Result<BTreeSet<PathBuf>, DeliveryError> {
    let mut found = BTreeSet::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(inside) = folders.pop() {
        let path = folder.join(&inside);
        for entry in std::fs::read_dir(&path).map_err(read_failed(&path))? {
            let entry = entry.map_err(read_failed(&path))?;
            let name = inside.join(entry.file_name());
            let kind = entry.file_type().map_err(read_failed(&path))?;
            if kind.is_dir() {
                folders.push(name);
            } else if kind.is_file() {
                found.insert(name);
            } else {
                return Err(DeliveryError::Link { name });
            }
        }
    }
    Ok(found)
}

pub(super) fn copy(
    from: &Path,
    digests: &BTreeMap<PathBuf, Digest>,
    to: &Path,
) -> Result<(), DeliveryError> {
    if let Some(name) = digests.keys().find(|name| !plain(name)) {
        return Err(DeliveryError::Outside { name: name.clone() });
    }
    let delivered = delivered(from)?;
    if let Some(name) = delivered.iter().find(|name| !digests.contains_key(*name)) {
        return Err(DeliveryError::Extra { name: name.clone() });
    }
    let programs = PROGRAMS.map(PathBuf::from);
    if let Some(name) = digests
        .keys()
        .chain(&programs)
        .find(|name| !delivered.contains(*name))
    {
        return Err(DeliveryError::Missing { name: name.clone() });
    }
    for (name, expected) in digests {
        let copy = to.join(name);
        let written = copy
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(from.join(name), &copy));
        written.map_err(|source| DeliveryError::Write {
            path: copy.clone(),
            source,
        })?;
        let found = File::open(&copy)
            .and_then(|copy| digest(&copy))
            .map_err(read_failed(&copy))?;
        if found != *expected {
            return Err(DeliveryError::Different { name: name.clone() });
        }
    }
    Ok(())
}

pub(super) fn clear(folder: &Path) -> Result<(), DeliveryError> {
    match std::fs::remove_dir_all(folder) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(DeliveryError::Write {
            path: folder.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
#[path = "../../../tests/platform/windows/delivery.rs"]
mod tests;
