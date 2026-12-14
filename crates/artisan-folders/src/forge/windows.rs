use super::{BrowseError, Child, MAX_LISTING};
use crate::{Failure, FolderId};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetFileInformationByHandle, GetLogicalDrives,
    },
};

impl From<&io::Error> for Failure {
    fn from(source: &io::Error) -> Self {
        if matches!(
            source.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ) {
            return Self::Gone;
        }
        if source.kind() == io::ErrorKind::PermissionDenied {
            return Self::Denied;
        }
        Self::Unavailable
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Identity {
    volume: u32,
    index: u64,
}

struct Entry {
    handle: File,
    identity: Identity,
    modified: i64,
}

fn open_entry(path: &Path) -> io::Result<Entry> {
    let handle = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    #[expect(
        unsafe_code,
        reason = "Win32 returns the volume and file ID for a live directory handle"
    )]
    unsafe {
        GetFileInformationByHandle(HANDLE(handle.as_raw_handle()), &raw mut info)?;
    }
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0)
        != FILE_ATTRIBUTE_DIRECTORY.0
    {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let stamp = info.ftLastWriteTime;
    let ticks = (u64::from(stamp.dwHighDateTime) << 32) | u64::from(stamp.dwLowDateTime);
    let modified = i64::try_from(ticks / 10_000_000)
        .expect("invariant: seconds in a Windows file time fit i64")
        - 11_644_473_600;
    Ok(Entry {
        handle,
        identity: Identity {
            volume: info.dwVolumeSerialNumber,
            index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        },
        modified,
    })
}

pub(super) struct Directory {
    _handles: Vec<File>,
}

pub(super) fn open(base: &Path, relative: &Path) -> Result<(Directory, Identity), BrowseError> {
    let mut path = base.to_owned();
    let mut entry = open_entry(&path).map_err(|source| BrowseError::Open {
        path: path.clone(),
        source,
    })?;
    let mut handles = Vec::new();
    for name in relative {
        handles.push(entry.handle);
        path.push(name);
        entry = open_entry(&path).map_err(|source| BrowseError::Open {
            path: path.clone(),
            source,
        })?;
    }
    handles.push(entry.handle);
    Ok((Directory { _handles: handles }, entry.identity))
}

pub(super) fn children(
    _directory: &Directory,
    path: &Path,
    folder: FolderId,
) -> Result<Vec<Child>, BrowseError> {
    let list_error = |source| BrowseError::List {
        path: path.to_owned(),
        source,
    };
    let entries = fs::read_dir(path).map_err(list_error)?;
    let mut folders = Vec::new();
    for result in entries {
        let entry = result.map_err(list_error)?;
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let metadata = entry.metadata().map_err(|source| BrowseError::Inspect {
            path: entry.path(),
            source,
        })?;
        if !metadata.is_dir()
            || metadata.file_attributes()
                & (FILE_ATTRIBUTE_HIDDEN.0
                    | FILE_ATTRIBUTE_SYSTEM.0
                    | FILE_ATTRIBUTE_REPARSE_POINT.0)
                != 0
        {
            continue;
        }
        let child = match open_entry(&entry.path()) {
            Ok(child) => child,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::PermissionDenied
                        | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(source) => {
                return Err(BrowseError::Inspect {
                    path: entry.path(),
                    source,
                });
            }
        };
        if folders.len() == MAX_LISTING {
            return Err(BrowseError::TooLarge(folder));
        }
        folders.push(Child {
            name,
            identity: child.identity,
            modified: child.modified,
        });
    }
    Ok(folders)
}

pub(super) fn drives() -> Result<Vec<std::path::PathBuf>, BrowseError> {
    #[expect(
        unsafe_code,
        reason = "GetLogicalDrives returns the letter bitmask without arguments"
    )]
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return Err(BrowseError::Drives(io::Error::last_os_error()));
    }
    Ok((b'A'..=b'Z')
        .filter(|letter| mask & (1 << (letter - b'A')) != 0)
        .map(|letter| std::path::PathBuf::from(format!("{}:\\", char::from(letter))))
        .collect())
}
