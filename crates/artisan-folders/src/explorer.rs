mod cloud;
#[expect(
    trivial_casts,
    clippy::inline_always,
    clippy::ref_as_ptr,
    reason = "windows-core generates the COM vtable and conversion implementations"
)]
mod dialog;
mod directory;

use crate::{
    Folder, FolderId, PickError,
    catalog::{Catalog, LookupError},
    desktop::Dialog,
};
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use windows::core::HSTRING;

#[derive(Debug, thiserror::Error)]
pub enum MountError {
    #[error("create projection at {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("inspect projection directory {}", path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("refusing to remove replaced directory {}", .0.display())]
    Replaced(PathBuf),
    #[error("remove temporary directory {}", path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("register projection at {}", path.display())]
    Register {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("connect projection at {}", path.display())]
    Connect {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("populate projection at {}", path.display())]
    Populate {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("disconnect projection at {}", path.display())]
    Disconnect {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("unregister projection at {}", path.display())]
    Unregister {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
}

#[derive(Debug, thiserror::Error)]
#[error("open the Windows project dialog")]
pub struct PanelError(#[from] windows::core::Error);

pub(super) fn choose(dialog: &Dialog) -> Result<Option<PathBuf>, PanelError> {
    Ok(dialog::pick(dialog)?)
}

struct Session {
    catalog: Mutex<Catalog>,
    paths: Mutex<HashMap<FolderId, PathBuf>>,
    opened: Mutex<BTreeMap<PathBuf, i64>>,
}

impl Session {
    fn children(&self, folder: FolderId, file: i64) -> Result<Arc<[Folder]>, LookupError> {
        let folders = self
            .catalog
            .lock()
            .expect("invariant: the Explorer catalog is intact")
            .list(folder)?;
        let parent = self.record(folder, &folders)?;
        self.opened
            .lock()
            .expect("invariant: open directories are recorded")
            .insert(parent, file);
        Ok(folders)
    }

    fn record(&self, folder: FolderId, folders: &[Folder]) -> Result<PathBuf, LookupError> {
        let mut paths = self
            .paths
            .lock()
            .expect("invariant: folder path map is intact");
        let parent = paths
            .get(&folder)
            .ok_or(LookupError::Missing(folder))?
            .clone();
        for child in folders {
            paths.insert(child.id, parent.join(&child.name));
        }
        Ok(parent)
    }
}

pub(super) fn project<T>(
    root: &Path,
    mut tree: Catalog,
    visit: impl FnOnce(&Mutex<Catalog>) -> Result<T, PickError>,
) -> Result<T, PickError> {
    let folders = tree.list(FolderId::ROOT)?;
    let session = Arc::new(Session {
        catalog: Mutex::new(tree),
        paths: Mutex::new(HashMap::from([(FolderId::ROOT, root.to_owned())])),
        opened: Mutex::new(BTreeMap::new()),
    });
    let path = HSTRING::from(root.as_os_str());
    session.record(FolderId::ROOT, &folders)?;
    fs::create_dir(root).map_err(|source| MountError::Create {
        path: root.to_owned(),
        source,
    })?;
    let identity = directory::identity(root, directory::Kind::Directory)?;
    if let Err(source) = cloud::register(&path) {
        directory::remove(root, identity)?;
        return Err(MountError::Register {
            path: root.to_owned(),
            source,
        }
        .into());
    }
    let result = match cloud::connect(&path, Arc::clone(&session)) {
        Ok(key) => {
            let result = match cloud::populate(&path, &folders) {
                Ok(()) => visit(&session.catalog),
                Err(source) => Err(MountError::Populate {
                    path: root.to_owned(),
                    source,
                }
                .into()),
            };
            cloud::disconnect(key).map_err(|source| MountError::Disconnect {
                path: root.to_owned(),
                source,
            })?;
            result
        }
        Err(source) => Err(MountError::Connect {
            path: root.to_owned(),
            source,
        }
        .into()),
    };
    if directory::identity(root, directory::Kind::SyncRoot)? != identity {
        return Err(MountError::Replaced(root.to_owned()).into());
    }
    cloud::unregister(&path).map_err(|source| MountError::Unregister {
        path: root.to_owned(),
        source,
    })?;
    let opened = std::mem::take(
        &mut *session
            .opened
            .lock()
            .expect("invariant: open directories are recorded"),
    );
    for (directory, file) in opened.into_iter().rev() {
        directory::remove(&directory, identity.child(file))?;
    }
    directory::remove(root, identity)?;
    result
}

#[cfg(test)]
#[path = "../tests/explorer.rs"]
mod tests;
