#[cfg(not(target_arch = "wasm32"))]
use std::{fs::File, io::Write as _};
#[cfg(windows)]
#[expect(unsafe_code, reason = "MoveFileExW is a Win32 call")]
mod write_through;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ReadConfigError {
    #[cfg(target_arch = "wasm32")]
    #[error("read {path} from browser storage")]
    BrowserStorage {
        path: PathBuf,
        #[source]
        source: BrowserStorageError,
    },
    #[error("resolve the Editor configuration file {name}")]
    Paths {
        name: &'static str,
        #[source]
        source: Box<artisan_paths::RootError>,
    },
    #[error("read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("decode {path}")]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum WriteConfigError {
    #[cfg(target_arch = "wasm32")]
    #[error("write {path} to browser storage")]
    BrowserStorage {
        path: PathBuf,
        #[source]
        source: BrowserStorageError,
    },
    #[error("resolve where the configuration is saved")]
    ReadLocation(#[source] ReadConfigError),
    #[error("{path} has no parent directory")]
    NoParent { path: PathBuf },
    #[error("create the directory {path}")]
    CreateDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("create a temporary file beside {path}")]
    CreateTemporary {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("restrict the temporary file beside {path}")]
    Restrict {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("encode {path}")]
    Encode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("write the temporary file beside {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("replace {path}")]
    Replace {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} already exists")]
    AlreadyExists { path: PathBuf },
    #[error("flush the directory of {path} to disk")]
    SyncDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateConfigError {
    #[error("lock {path}")]
    Lock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the current contents before changing them")]
    Read(#[source] ReadConfigError),
    #[error("save the change")]
    Write(#[source] WriteConfigError),
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> Result<T, ReadConfigError> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|source| ReadConfigError::Decode {
            path: path.to_owned(),
            source,
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(source) => Err(ReadConfigError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

#[derive(Clone, Copy)]
#[cfg(not(target_arch = "wasm32"))]
enum Replacement {
    Overwrite,
    CreateOnly,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), WriteConfigError> {
    publish(path, value, Replacement::Overwrite)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn create<T: Serialize>(path: &Path, value: &T) -> Result<(), WriteConfigError> {
    publish(path, value, Replacement::CreateOnly)
}

pub(crate) fn update<T, R>(
    path: &Path,
    change: impl FnOnce(&mut T) -> R,
) -> Result<(T, R), UpdateConfigError>
where
    T: Default + Serialize + for<'de> Deserialize<'de>,
{
    #[cfg(not(target_arch = "wasm32"))]
    let _lock = lock(path)?;
    let mut value = read(path).map_err(UpdateConfigError::Read)?;
    let outcome = change(&mut value);
    write(path, &value).map_err(UpdateConfigError::Write)?;
    Ok((value, outcome))
}

#[cfg(not(target_arch = "wasm32"))]
fn lock(path: &Path) -> Result<File, UpdateConfigError> {
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let lock_path = PathBuf::from(lock_path);
    let failed = |source| UpdateConfigError::Lock {
        path: lock_path.clone(),
        source,
    };
    if let Some(parent) = lock_path.parent() {
        artisan_paths::private::create_directories(parent).map_err(failed)?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(failed)?;
    file.lock().map_err(failed)?;
    Ok(file)
}

#[cfg(not(target_arch = "wasm32"))]
fn publish<T: Serialize>(
    path: &Path,
    value: &T,
    replacement: Replacement,
) -> Result<(), WriteConfigError> {
    let path_buf = || path.to_owned();
    let parent = path
        .parent()
        .ok_or_else(|| WriteConfigError::NoParent { path: path_buf() })?;
    artisan_paths::private::create_directories(parent).map_err(|source| {
        WriteConfigError::CreateDirectory {
            path: parent.to_owned(),
            source,
        }
    })?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|source| {
        WriteConfigError::CreateTemporary {
            path: path_buf(),
            source,
        }
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(temporary.path(), std::fs::Permissions::from_mode(0o600))
            .map_err(|source| WriteConfigError::Restrict {
                path: path_buf(),
                source,
            })?;
    }
    serde_json::to_writer_pretty(temporary.as_file_mut(), value).map_err(|source| {
        WriteConfigError::Encode {
            path: path_buf(),
            source,
        }
    })?;
    temporary
        .flush()
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|source| WriteConfigError::Write {
            path: path_buf(),
            source,
        })?;
    match put_in_place(temporary, path, replacement) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(WriteConfigError::AlreadyExists { path: path_buf() });
        }
        Err(source) => {
            return Err(WriteConfigError::Replace {
                path: path_buf(),
                source,
            });
        }
    }
    sync_directory(parent, path)
}

#[cfg(not(windows))]
#[cfg(not(target_arch = "wasm32"))]
fn put_in_place(
    temporary: tempfile::NamedTempFile,
    path: &Path,
    replacement: Replacement,
) -> std::io::Result<()> {
    match replacement {
        Replacement::Overwrite => temporary.persist(path),
        Replacement::CreateOnly => temporary.persist_noclobber(path),
    }
    .map(drop)
    .map_err(|failed| failed.error)
}

#[cfg(windows)]
#[cfg(not(target_arch = "wasm32"))]
fn put_in_place(
    temporary: tempfile::NamedTempFile,
    path: &Path,
    replacement: Replacement,
) -> std::io::Result<()> {
    let mut written = temporary.into_temp_path();
    write_through::rename(
        &written,
        path,
        matches!(replacement, Replacement::Overwrite),
    )?;
    written.disable_cleanup(true);
    Ok(())
}

#[cfg(windows)]
pub fn move_folder_through(from: &Path, to: &Path) -> std::io::Result<()> {
    write_through::move_folder(from, to)
}

#[cfg(unix)]
#[cfg(not(target_arch = "wasm32"))]
fn sync_directory(parent: &Path, path: &Path) -> Result<(), WriteConfigError> {
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| WriteConfigError::SyncDirectory {
            path: path.to_owned(),
            source,
        })
}

#[cfg(not(unix))]
#[cfg(not(target_arch = "wasm32"))]
fn sync_directory(_parent: &Path, path: &Path) -> Result<(), WriteConfigError> {
    File::options()
        .write(true)
        .open(path)
        .and_then(|replaced| replaced.sync_all())
        .map_err(|source| WriteConfigError::SyncDirectory {
            path: path.to_owned(),
            source,
        })
}

#[cfg(target_arch = "wasm32")]
#[derive(Debug, thiserror::Error)]
pub enum BrowserStorageError {
    #[error("the Editor has no browser window")]
    NoWindow,
    #[error("the browser has disabled local storage")]
    Unavailable,
    #[error("the browser refused access to local storage: {reason}")]
    Access { reason: String },
    #[error("the browser refused the configuration change: {reason}")]
    Persist { reason: String },
}

#[cfg(target_arch = "wasm32")]
fn browser_storage(path: &Path) -> Result<web_sys::Storage, BrowserStorageError> {
    let window = web_sys::window().ok_or(BrowserStorageError::NoWindow)?;
    let private = path.ends_with("last-conversation.json")
        || path
            .parent()
            .is_some_and(|parent| parent.ends_with("snapshots"));
    let storage = if private {
        window.session_storage()
    } else {
        window.local_storage()
    };
    storage
        .map_err(|refusal| BrowserStorageError::Access {
            reason: format!("{refusal:?}"),
        })?
        .ok_or(BrowserStorageError::Unavailable)
}

#[cfg(target_arch = "wasm32")]
fn storage_key(path: &Path) -> String {
    format!("com.artisanstreet.editor:{}", path.display())
}

#[cfg(target_arch = "wasm32")]
pub fn read<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> Result<T, ReadConfigError> {
    let storage = |source| ReadConfigError::BrowserStorage {
        path: path.to_owned(),
        source,
    };
    let content = browser_storage(path)
        .map_err(storage)?
        .get_item(&storage_key(path))
        .map_err(|refusal| {
            storage(BrowserStorageError::Access {
                reason: format!("{refusal:?}"),
            })
        })?;
    match content {
        None => Ok(T::default()),
        Some(content) => serde_json::from_str(&content).map_err(|source| ReadConfigError::Decode {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(target_arch = "wasm32")]
pub fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), WriteConfigError> {
    let content = serde_json::to_string(value).map_err(|source| WriteConfigError::Encode {
        path: path.to_owned(),
        source,
    })?;
    let storage = |source| WriteConfigError::BrowserStorage {
        path: path.to_owned(),
        source,
    };
    browser_storage(path)
        .map_err(storage)?
        .set_item(&storage_key(path), &content)
        .map_err(|refusal| {
            storage(BrowserStorageError::Persist {
                reason: format!("{refusal:?}"),
            })
        })
}
