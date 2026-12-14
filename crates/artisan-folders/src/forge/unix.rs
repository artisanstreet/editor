use super::{BrowseError, Child, MAX_LISTING};
use crate::{Failure, FolderId};
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat},
    io::Errno,
};

use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

pub(super) type Directory = OwnedFd;

impl From<&Errno> for Failure {
    fn from(source: &Errno) -> Self {
        match *source {
            Errno::NOENT | Errno::NOTDIR | Errno::LOOP => Self::Gone,
            Errno::ACCESS | Errno::PERM => Self::Denied,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Identity {
    device: fs::Dev,
    inode: u64,
}

impl From<&Stat> for Identity {
    fn from(stat: &Stat) -> Self {
        Self {
            device: stat.st_dev,
            inode: stat.st_ino,
        }
    }
}

fn open_flags() -> OFlags {
    OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW
}

pub(super) fn open(base: &Path, relative: &Path) -> Result<(OwnedFd, Identity), BrowseError> {
    let mut fd =
        fs::open(base, open_flags(), Mode::empty()).map_err(|source| BrowseError::Open {
            path: base.to_owned(),
            source,
        })?;
    for name in relative {
        fd = fs::openat(&fd, name, open_flags(), Mode::empty()).map_err(|source| {
            BrowseError::Open {
                path: base.join(relative),
                source,
            }
        })?;
    }
    let stat = fs::fstat(&fd).map_err(|source| BrowseError::Inspect {
        path: base.join(relative),
        source,
    })?;
    Ok((fd, Identity::from(&stat)))
}

pub(super) fn children(
    fd: &OwnedFd,
    path: &Path,
    folder: FolderId,
) -> Result<Vec<Child>, BrowseError> {
    let list_error = |source| BrowseError::List {
        path: path.to_owned(),
        source,
    };
    let entries = Dir::read_from(fd).map_err(list_error)?;
    let mut folders = Vec::new();
    for result in entries {
        let entry = result.map_err(list_error)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes().starts_with(b".")
            || !matches!(entry.file_type(), FileType::Directory | FileType::Unknown)
        {
            continue;
        }
        let stat = match fs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(source) => {
                return Err(BrowseError::Inspect {
                    path: path.join(name),
                    source,
                });
            }
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
            continue;
        }
        if folders.len() == MAX_LISTING {
            return Err(BrowseError::TooLarge(folder));
        }

        folders.push(Child {
            name: name.to_owned(),
            identity: Identity::from(&stat),
            modified: stat.st_mtime,
        });
    }
    Ok(folders)
}
