use super::MountError;
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FileDispositionInfo, GetFileInformationByHandle,
        SetFileInformationByHandle,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Identity {
    volume: u32,
    file: i64,
}

impl Identity {
    pub(super) fn child(self, file: i64) -> Self {
        Self {
            volume: self.volume,
            file,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Directory,
    SyncRoot,
}

fn open(path: &Path, kind: Kind) -> io::Result<(File, Identity)> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0 | DELETE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &raw mut info)?;
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        || (matches!(kind, Kind::Directory)
            && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
    {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    let id = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((
        file,
        Identity {
            volume: info.dwVolumeSerialNumber,
            file: id.cast_signed(),
        },
    ))
}

pub(super) fn identity(path: &Path, kind: Kind) -> Result<Identity, MountError> {
    let (_directory, id) = open(path, kind).map_err(|source| MountError::Inspect {
        path: path.to_owned(),
        source,
    })?;
    Ok(id)
}

pub(super) fn remove(path: &Path, expected: Identity) -> Result<(), MountError> {
    let (directory, id) = match open(path, Kind::Directory) {
        Ok(opened) => opened,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(MountError::Inspect {
                path: path.to_owned(),
                source,
            });
        }
    };
    if expected != id {
        return Err(MountError::Replaced(path.to_owned()));
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(directory.as_raw_handle()),
            FileDispositionInfo,
            ptr::from_ref(&disposition).cast(),
            super::cloud::size::<FILE_DISPOSITION_INFO>(),
        )
    }
    .map_err(|source| MountError::Remove {
        path: path.to_owned(),
        source: source.into(),
    })
}
