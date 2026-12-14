mod dav;
#[expect(
    unsafe_code,
    reason = "AppKit delegates use Objective-C callbacks retained for the duration of the modal panel"
)]
mod panel;

use crate::{FolderId, PickError, catalog::Catalog};
pub(super) use panel::PanelError;
use std::{
    fs, io,
    net::Ipv4Addr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    process::Command,
    runtime::{Builder, Runtime},
};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum MountError {
    #[error("the mount needs a new absolute path, got {}",.0.display())]
    Root(PathBuf),
    #[error("create directory {}",path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("inspect volume {}",path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("a different directory or volume has replaced the projection at {}",.0.display())]
    Replaced(PathBuf),
    #[error("remove the empty mount point {}",path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("launch {tool} for {}",path.display())]
    Launch {
        tool: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{tool} exited with {status} for {}",path.display())]
    Command {
        tool: &'static str,
        path: PathBuf,
        status: ExitStatus,
    },
    #[error("start the local filesystem adapter")]
    Runtime(#[source] io::Error),
    #[error("listen for the macOS filesystem client on loopback")]
    Listen(#[source] io::Error),
    #[error("inspect local mount endpoint")]
    Address(#[source] io::Error),
    #[error("timed out running {tool} for {}", path.display())]
    TimedOut {
        tool: &'static str,
        path: PathBuf,
        #[source]
        source: tokio::time::error::Elapsed,
    },
}

pub(super) fn choose(dialog: &crate::desktop::Dialog) -> Result<Option<PathBuf>, PanelError> {
    panel::choose(dialog)
}

fn command(
    runtime: &Runtime,
    tool: &'static str,
    root: &Path,
    args: &[&str],
) -> Result<(), MountError> {
    let output = runtime
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(20),
                Command::new(tool)
                    .args(args)
                    .arg(root)
                    .kill_on_drop(true)
                    .output(),
            )
            .await
        })
        .map_err(|source| MountError::TimedOut {
            tool,
            path: root.to_owned(),
            source,
        })?
        .map_err(|source| MountError::Launch {
            tool,
            path: root.to_owned(),
            source,
        })?;
    if !output.status.success() {
        return Err(MountError::Command {
            tool,
            path: root.to_owned(),
            status: output.status,
        });
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
}

fn identity(root: &Path) -> Result<Identity, MountError> {
    let metadata = fs::symlink_metadata(root).map_err(|source| MountError::Inspect {
        path: root.to_owned(),
        source,
    })?;
    Ok(Identity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

pub(super) fn project<T>(
    root: &Path,
    mut tree: Catalog,
    visit: impl FnOnce(&Mutex<Catalog>) -> Result<T, PickError>,
) -> Result<T, PickError> {
    let Some(label) = root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|_| root.is_absolute())
    else {
        return Err(MountError::Root(root.to_owned()).into());
    };
    tree.list(FolderId::ROOT)?;
    let catalog = Arc::new(Mutex::new(tree));
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(MountError::Runtime)?;
    let listener = runtime
        .block_on(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
        .map_err(MountError::Listen)?;
    let address = listener
        .local_addr()
        .map_err(MountError::Address)?
        .to_string();
    let prefix = format!("/{}", Uuid::now_v7().simple());
    let url = format!("http://{address}{prefix}/");
    let app = dav::router(Arc::clone(&catalog), address, prefix);
    let service = runtime.spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            tracing::error!(%error, "Finder filesystem server failed");
        }
    });
    fs::create_dir(root).map_err(|source| MountError::Create {
        path: root.to_owned(),
        source,
    })?;
    let local = identity(root)?;
    let flags = "rdonly,nobrowse,nosuid,nodev,noexec";
    let result = command(
        &runtime,
        "/sbin/mount_webdav",
        root,
        &["-S", "-o", flags, "-v", label, &url],
    )
    .map_err(PickError::Mount)
    .and_then(|()| {
        let mounted = identity(root)?;
        if mounted.device == local.device {
            return Err(MountError::Replaced(root.to_owned()).into());
        }
        let result = visit(&catalog);
        if identity(root)? != mounted {
            return Err(MountError::Replaced(root.to_owned()).into());
        }
        if let Err(error) = command(&runtime, "/sbin/umount", root, &[]) {
            tracing::warn!(%error, "Finder still has the project volume open");
            if identity(root)? == mounted {
                command(&runtime, "/sbin/umount", root, &["-f"])?;
            }
        }
        result
    });
    service.abort();
    if identity(root)? != local {
        return Err(MountError::Replaced(root.to_owned()).into());
    }
    fs::remove_dir(root).map_err(|source| MountError::Remove {
        path: root.to_owned(),
        source,
    })?;
    result
}

#[cfg(test)]
#[path = "../tests/finder.rs"]
mod tests;
