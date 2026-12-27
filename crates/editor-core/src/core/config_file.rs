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
    #[cfg(target_arch = "wasm32")]
    #[error("decode the bytes of {path}")]
    DecodeBytes {
        path: PathBuf,
        #[source]
        source: base64::DecodeError,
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
pub enum MoveConfigError {
    #[cfg(target_arch = "wasm32")]
    #[error("move {from} to {to} in browser storage")]
    BrowserStorage {
        from: PathBuf,
        to: PathBuf,
        #[source]
        source: BrowserStorageError,
    },
    #[cfg(not(target_arch = "wasm32"))]
    #[error("move {from} to {to}")]
    Rename {
        from: PathBuf,
        to: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum DiscardConfigError {
    #[cfg(target_arch = "wasm32")]
    #[error("remove {path} from browser storage")]
    BrowserStorage {
        path: PathBuf,
        #[source]
        source: BrowserStorageError,
    },
    #[cfg(not(target_arch = "wasm32"))]
    #[error("remove {path}")]
    Remove {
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
    publish(path, Replacement::Overwrite, encode(path, value))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), WriteConfigError> {
    publish(path, Replacement::Overwrite, |file| {
        file.write_all(bytes)
            .map_err(|source| WriteConfigError::Write {
                path: path.to_owned(),
                source,
            })
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, ReadConfigError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ReadConfigError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn discard(path: &Path) -> Result<(), DiscardConfigError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(DiscardConfigError::Remove {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn move_aside(from: &Path, to: &Path) -> Result<(), MoveConfigError> {
    std::fs::rename(from, to).map_err(|source| MoveConfigError::Rename {
        from: from.to_owned(),
        to: to.to_owned(),
        source,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn encode<T: Serialize>(
    path: &Path,
    value: &T,
) -> impl FnOnce(&mut File) -> Result<(), WriteConfigError> {
    move |file| {
        serde_json::to_writer_pretty(file, value).map_err(|source| WriteConfigError::Encode {
            path: path.to_owned(),
            source,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn create<T: Serialize>(path: &Path, value: &T) -> Result<(), WriteConfigError> {
    publish(path, Replacement::CreateOnly, encode(path, value))
}

pub fn update<T, R>(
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
fn publish(
    path: &Path,
    replacement: Replacement,
    fill: impl FnOnce(&mut File) -> Result<(), WriteConfigError>,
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
    fill(temporary.as_file_mut())?;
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

#[cfg(target_arch = "wasm32")]
pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), WriteConfigError> {
    use base64::Engine as _;
    write(
        path,
        &base64::engine::general_purpose::STANDARD.encode(bytes),
    )
}

#[cfg(target_arch = "wasm32")]
pub fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, ReadConfigError> {
    use base64::Engine as _;
    let Some(encoded) = read::<Option<String>>(path)? else {
        return Ok(None);
    };
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map(Some)
        .map_err(|source| ReadConfigError::DecodeBytes {
            path: path.to_owned(),
            source,
        })
}

#[cfg(target_arch = "wasm32")]
pub fn discard(path: &Path) -> Result<(), DiscardConfigError> {
    let failed = |source| DiscardConfigError::BrowserStorage {
        path: path.to_owned(),
        source,
    };
    browser_storage(path)
        .map_err(failed)?
        .remove_item(&storage_key(path))
        .map_err(|refusal| {
            failed(BrowserStorageError::Persist {
                reason: format!("{refusal:?}"),
            })
        })
}

#[cfg(target_arch = "wasm32")]
pub fn move_aside(from: &Path, to: &Path) -> Result<(), MoveConfigError> {
    let failed = |source| MoveConfigError::BrowserStorage {
        from: from.to_owned(),
        to: to.to_owned(),
        source,
    };
    let refused = |refusal: wasm_bindgen::JsValue| {
        failed(BrowserStorageError::Persist {
            reason: format!("{refusal:?}"),
        })
    };
    let storage = browser_storage(from).map_err(failed)?;
    let Some(content) = storage.get_item(&storage_key(from)).map_err(refused)? else {
        return Ok(());
    };
    storage
        .set_item(&storage_key(to), &content)
        .map_err(refused)?;
    storage.remove_item(&storage_key(from)).map_err(refused)
}

#[cfg(target_arch = "wasm32")]
pub fn stored_under(folder: &Path) -> Result<Vec<PathBuf>, BrowserStorageError> {
    let access = |refusal: wasm_bindgen::JsValue| BrowserStorageError::Access {
        reason: format!("{refusal:?}"),
    };
    let storage = browser_storage(folder)?;
    let prefix = format!("{}/", storage_key(folder));
    let mut found = Vec::new();
    for index in 0..storage.length().map_err(access)? {
        if let Some(key) = storage.key(index).map_err(access)?
            && let Some(name) = key.strip_prefix(&prefix)
        {
            found.push(folder.join(name));
        }
    }
    Ok(found)
}
