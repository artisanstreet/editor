use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt as _, OsStringExt as _},
        io::FromRawHandle as _,
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{HANDLE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING},
        Storage::FileSystem::{
            FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ,
            QueryDosDeviceW,
        },
        System::IO::IO_STATUS_BLOCK,
    },
    core::{PCWSTR, PWSTR},
};

const EVERY_DEVICE: &str = r"\\?\GLOBALROOT";
const LOCAL_VOLUME: &str = r"\Device\HarddiskVolume";
const LONGEST_DEVICE: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub enum LocalFileError {
    #[error("{path} is not a file on a drive of this computer")]
    Elsewhere { path: PathBuf },
    #[error("find the drive that holds {path}")]
    Drive {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("the path {path} is too long")]
    TooLong { path: PathBuf },
    #[error("open {path} without following links")]
    Open {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
}

impl From<LocalFileError> for io::Error {
    fn from(error: LocalFileError) -> Self {
        let kind = match &error {
            LocalFileError::Elsewhere { .. } => io::ErrorKind::PermissionDenied,
            LocalFileError::TooLong { .. } => io::ErrorKind::InvalidFilename,
            LocalFileError::Drive { source, .. } | LocalFileError::Open { source, .. } => {
                Self::from_raw_os_error(source.code().0 & 0xffff).kind()
            }
        };
        Self::new(kind, error)
    }
}

fn on_a_local_volume(device: &str) -> bool {
    device
        .strip_prefix(LOCAL_VOLUME)
        .and_then(|rest| rest.split_once('\\'))
        .is_some_and(|(number, file)| {
            !number.is_empty()
                && number.bytes().all(|digit| digit.is_ascii_digit())
                && !file.is_empty()
                && file
                    .split('\\')
                    .all(|part| !["", ".", ".."].contains(&part) && !part.contains(['/', ':']))
        })
}

fn drive(letter: u8, path: &Path) -> Result<OsString, LocalFileError> {
    let name: Vec<u16> = [u16::from(letter), u16::from(b':'), 0].to_vec();
    let mut device = [0_u16; LONGEST_DEVICE];
    let length = unsafe { QueryDosDeviceW(PCWSTR(name.as_ptr()), Some(&mut device)) };
    if length == 0 {
        return Err(LocalFileError::Drive {
            path: path.to_owned(),
            source: windows::core::Error::from_thread(),
        });
    }
    let end = device
        .iter()
        .position(|word| *word == 0)
        .unwrap_or(LONGEST_DEVICE);
    Ok(OsString::from_wide(&device[..end]))
}

pub fn device_path(path: &Path) -> Result<PathBuf, LocalFileError> {
    let elsewhere = || LocalFileError::Elsewhere {
        path: path.to_owned(),
    };
    let device = if let Some(device) = path
        .to_str()
        .and_then(|text| text.strip_prefix(EVERY_DEVICE))
    {
        OsString::from(device)
    } else {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return Err(elsewhere());
        };
        let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
            return Err(elsewhere());
        };
        let mut device = drive(letter, path)?;
        for part in path.components().skip(1) {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => {
                    device.push(r"\");
                    device.push(name);
                }
                Component::Prefix(_) | Component::CurDir | Component::ParentDir => {
                    return Err(elsewhere());
                }
            }
        }
        device
    };
    if device.to_str().is_some_and(on_a_local_volume) {
        let mut whole = OsString::from(EVERY_DEVICE);
        whole.push(device);
        Ok(PathBuf::from(whole))
    } else {
        Err(elsewhere())
    }
}

pub fn from_device(device: &OsStr) -> Result<PathBuf, LocalFileError> {
    let mut whole = OsString::from(EVERY_DEVICE);
    whole.push(device);
    device_path(Path::new(&whole))
}

pub fn open(path: &Path) -> Result<File, LocalFileError> {
    let whole = device_path(path)?;
    let mut name: Vec<u16> = whole
        .as_os_str()
        .encode_wide()
        .skip(EVERY_DEVICE.len())
        .collect();
    let bytes = u16::try_from(name.len() * 2).map_err(|error| {
        tracing::debug!(%error, "a file path does not fit Windows");
        LocalFileError::TooLong {
            path: path.to_owned(),
        }
    })?;
    let name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: PWSTR(name.as_mut_ptr()),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: u32::try_from(size_of::<OBJECT_ATTRIBUTES>())
            .expect("invariant: object attributes fit in u32"),
        ObjectName: &raw const name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        ..OBJECT_ATTRIBUTES::default()
    };
    let mut handle = HANDLE::default();
    let mut status = IO_STATUS_BLOCK::default();
    unsafe {
        NtCreateFile(
            &raw mut handle,
            FILE_GENERIC_READ,
            &raw const attributes,
            &raw mut status,
            None,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
            None,
            0,
        )
    }
    .ok()
    .map_err(|source| LocalFileError::Open {
        path: path.to_owned(),
        source,
    })?;
    Ok(unsafe { File::from_raw_handle(handle.0) })
}

#[cfg(test)]
#[path = "../tests/local_file.rs"]
mod tests;
