mod panel;
mod volume;

use crate::{PickError, catalog::Catalog};
use fuser::{Config, MountOption, Session};
pub(super) use panel::{PanelError, choose};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Debug, thiserror::Error)]
pub enum MountError {
    #[error("create the project mount at {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("inspect the mount at {}", path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("mount the project folders at {}", path.display())]
    Mount {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("unmount the project folders at {}", path.display())]
    Unmount {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("a different directory replaced the project mount at {}", .0.display())]
    Replaced(PathBuf),
    #[error("remove the empty project mount at {}", path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn identity(path: &Path) -> Result<(u64, u64), MountError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| MountError::Inspect {
        path: path.to_owned(),
        source,
    })?;
    Ok((metadata.dev(), metadata.ino()))
}

pub(super) fn project<T>(
    root: &Path,
    tree: Catalog,
    visit: impl FnOnce(&Mutex<Catalog>) -> Result<T, PickError>,
) -> Result<T, PickError> {
    let tree = Arc::new(volume::Tree::new(tree));
    let mut config = Config::default();
    config.mount_options = vec![
        MountOption::FSName("Artisan".into()),
        MountOption::RO,
        MountOption::NoDev,
        MountOption::NoSuid,
        MountOption::NoExec,
        MountOption::DefaultPermissions,
        MountOption::NoAtime,
    ];
    fs::create_dir(root).map_err(|source| MountError::Create {
        path: root.to_owned(),
        source,
    })?;
    let local = identity(root)?;
    let result = mounted(root, tree, &config, visit);
    if identity(root)? != local {
        return Err(MountError::Replaced(root.to_owned()).into());
    }
    fs::remove_dir(root).map_err(|source| MountError::Remove {
        path: root.to_owned(),
        source,
    })?;
    result
}

fn mounted<T>(
    root: &Path,
    tree: Arc<volume::Tree>,
    config: &Config,
    visit: impl FnOnce(&Mutex<Catalog>) -> Result<T, PickError>,
) -> Result<T, PickError> {
    let mount_error = |source| MountError::Mount {
        path: root.to_owned(),
        source,
    };
    let mut session = Session::new(tree.share(), root, config).map_err(mount_error)?;
    let mut control = session.unmount_callable();
    let path = root.to_owned();
    let _worker = std::thread::Builder::new()
        .name("project-folders".into())
        .spawn(move || {
            if let Err(error) = session.run() {
                tracing::error!(path = %path.display(), %error, "The project volume stopped");
            }
        })
        .map_err(mount_error)?;
    let mounted = identity(root);
    let result = match mounted {
        Ok(id) => {
            let result = visit(&tree.catalog);
            if identity(root)? != id {
                return Err(MountError::Replaced(root.to_owned()).into());
            }
            result
        }
        Err(error) => Err(error.into()),
    };
    drop(tree);
    control.unmount().map_err(|source| MountError::Unmount {
        path: root.to_owned(),
        source,
    })?;
    result
}

#[cfg(test)]
#[path = "../tests/linux.rs"]
mod tests;
