use crate::broker::admission::digest;
use rustix::fs::{Mode, OFlags};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::File,
    os::unix::fs::MetadataExt as _,
    path::{Component, Path, PathBuf},
};

const MOST_LINKS: usize = 40;
const WRITABLE_BY_OTHERS: u32 = 0o022;

pub(super) type Fingerprint = [u8; 32];
type Digests = BTreeMap<PathBuf, Fingerprint>;

#[derive(Debug, thiserror::Error)]
pub enum TrustError {
    #[error("read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not an absolute path")]
    Relative { path: PathBuf },
    #[error("{path} follows too many links")]
    Links { path: PathBuf },
    #[error("{path} belongs to user {user}, so it can change while it is installed")]
    Owned { path: PathBuf, user: u32 },
    #[error("other accounts can write to {path}, so it can change while it is installed")]
    Writable { path: PathBuf },
    #[error("{path} is not an ordinary file")]
    NotAFile { path: PathBuf },
    #[error("{name:?} does not name a file inside the delivery")]
    Name { name: PathBuf },
    #[error("{name:?} is missing from the delivery")]
    Missing { name: PathBuf },
    #[error("{name:?} is in the delivery but was not expected")]
    Extra { name: PathBuf },
    #[error("{name:?} is not the file that was approved")]
    Different { name: PathBuf },
}

fn read_failed(path: &Path) -> impl FnOnce(std::io::Error) -> TrustError {
    let path = path.to_owned();
    move |source| TrustError::Read { path, source }
}

fn guarded(path: &Path) -> Result<std::fs::Metadata, TrustError> {
    let about = std::fs::symlink_metadata(path).map_err(read_failed(path))?;
    if about.uid() != 0 {
        return Err(TrustError::Owned {
            path: path.to_owned(),
            user: about.uid(),
        });
    }
    if !about.file_type().is_symlink() && about.mode() & WRITABLE_BY_OTHERS != 0 {
        return Err(TrustError::Writable {
            path: path.to_owned(),
        });
    }
    Ok(about)
}

pub(super) fn protected(path: &Path) -> Result<PathBuf, TrustError> {
    if !path.is_absolute() {
        return Err(TrustError::Relative {
            path: path.to_owned(),
        });
    }
    let parts = |path: &Path| -> Vec<OsString> {
        path.components()
            .rev()
            .filter_map(|part| match part {
                Component::Normal(name) => Some(name.to_owned()),
                Component::ParentDir => Some(OsString::from("..")),
                Component::Prefix(_) | Component::RootDir | Component::CurDir => None,
            })
            .collect()
    };
    let mut remaining = parts(path);
    let mut reached = PathBuf::from("/");
    let mut links = 0;
    guarded(&reached)?;
    while let Some(part) = remaining.pop() {
        if part == ".." {
            reached.pop();
            continue;
        }
        let next = reached.join(part);
        if !guarded(&next)?.file_type().is_symlink() {
            reached = next;
            continue;
        }
        links += 1;
        if links > MOST_LINKS {
            return Err(TrustError::Links {
                path: path.to_owned(),
            });
        }
        let target = std::fs::read_link(&next).map_err(read_failed(&next))?;
        if target.is_absolute() {
            reached = PathBuf::from("/");
        }
        remaining.extend(parts(&target));
    }
    Ok(reached)
}

pub(super) fn open(path: &Path) -> Result<File, TrustError> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = File::from(
        rustix::fs::open(path, flags, Mode::empty())
            .map_err(|error| read_failed(path)(error.into()))?,
    );
    if file.metadata().map_err(read_failed(path))?.is_file() {
        Ok(file)
    } else {
        Err(TrustError::NotAFile {
            path: path.to_owned(),
        })
    }
}

pub(super) fn hash(path: &Path) -> Result<Fingerprint, TrustError> {
    digest(&open(path)?).map_err(read_failed(path))
}

fn plain(name: &Path) -> bool {
    let mut parts = name.components().peekable();
    parts.peek().is_some() && parts.all(|part| matches!(part, Component::Normal(_)))
}

fn delivered(folder: &Path) -> Result<BTreeSet<PathBuf>, TrustError> {
    let mut found = BTreeSet::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(inside) = folders.pop() {
        let path = folder.join(&inside);
        for entry in std::fs::read_dir(&path).map_err(read_failed(&path))? {
            let entry = entry.map_err(read_failed(&path))?;
            let kind = entry.file_type().map_err(read_failed(&entry.path()))?;
            let name = inside.join(entry.file_name());
            if kind.is_dir() {
                folders.push(name);
            } else if kind.is_file() {
                found.insert(name);
            } else {
                return Err(TrustError::NotAFile { path: entry.path() });
            }
        }
    }
    Ok(found)
}

pub(super) fn expected(folder: &Path, digests: &Digests) -> Result<(), TrustError> {
    if let Some(name) = digests.keys().find(|name| !plain(name)) {
        return Err(TrustError::Name { name: name.clone() });
    }
    let delivered = delivered(folder)?;
    if let Some(name) = delivered.iter().find(|name| !digests.contains_key(*name)) {
        return Err(TrustError::Extra { name: name.clone() });
    }
    match digests.keys().find(|name| !delivered.contains(*name)) {
        Some(name) => Err(TrustError::Missing { name: name.clone() }),
        None => Ok(()),
    }
}

pub(super) fn verify(folder: &Path, digests: &Digests) -> Result<(), TrustError> {
    expected(folder, digests)?;
    for (name, digest) in digests {
        if hash(&folder.join(name))? != *digest {
            return Err(TrustError::Different { name: name.clone() });
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/platform/linux/trust.rs"]
mod tests;
