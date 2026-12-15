mod cloud;
mod directory;

use crate::{
    Dialog, Failure, Folder, FolderId, PickError, SourceError,
    catalog::{Catalog, LookupError},
    desktop,
};
use directory::{Identity, Kind};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;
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
    #[error("populate projection at {}", path.display())]
    Populate {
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

#[derive(Debug, Deserialize, Serialize)]
pub enum DialogEvent {
    Visit { sequence: u64, path: PathBuf },
    Abandon,
    Finish(Option<PathBuf>),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct FolderUpdate {
    pub sequence: u64,
    pub listing: Listing,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub enum Listing {
    Waiting,
    Ready,
    Declined(Failure),
    Timeout,
    Network,
}

impl FolderUpdate {
    async fn send(self, replies: &mut (impl AsyncWrite + Unpin)) -> Result<(), PickError> {
        let mut bytes = serde_json::to_vec(&self).map_err(PickError::Encode)?;
        bytes.push(b'\n');
        replies
            .write_all(&bytes)
            .await
            .map_err(PickError::Configure)
    }
}

struct Projection<'a> {
    root: &'a Path,
    catalog: Catalog,
    directories: BTreeMap<PathBuf, Identity>,
}

impl Projection<'_> {
    fn folder(&mut self, path: &Path) -> Result<FolderId, PickError> {
        let expected = self
            .directories
            .get(path)
            .ok_or_else(|| LookupError::Component(path.to_owned()))?;
        let kind = if path == self.root {
            Kind::SyncRoot
        } else {
            Kind::Directory
        };
        if directory::identity(path, kind)? != *expected {
            return Err(MountError::Replaced(path.to_owned()).into());
        }
        Ok(self.catalog.select(self.root, path)?)
    }

    fn populate(&mut self, path: &Path, folders: &[Folder]) -> Result<(), MountError> {
        cloud::populate(path, folders, |child| {
            let child = path.join(&child.name);
            let identity = directory::identity(&child, Kind::Directory)?;
            self.directories.insert(child, identity);
            Ok(())
        })
    }

    fn open(&mut self, initial: &Path) -> Result<(), PickError> {
        let mut trail = initial
            .ancestors()
            .take_while(|path| path.starts_with(self.root))
            .collect::<Vec<_>>();
        while let Some(path) = trail.pop() {
            let id = self.folder(path)?;
            let folders = self.catalog.list(id)?;
            self.populate(path, &folders)?;
        }
        Ok(())
    }

    fn close(self, identity: Identity) -> Result<(), MountError> {
        if directory::identity(self.root, Kind::SyncRoot)? != identity {
            return Err(MountError::Replaced(self.root.to_owned()));
        }
        cloud::unregister(&HSTRING::from(self.root.as_os_str())).map_err(|source| {
            MountError::Unregister {
                path: self.root.to_owned(),
                source,
            }
        })?;
        let mut result = Ok(());
        for (path, expected) in self.directories.into_iter().rev() {
            if let Err(error) = directory::remove(&path, expected) {
                if result.is_ok() {
                    result = Err(error);
                } else {
                    tracing::warn!(?error, "Cannot remove another projected directory");
                }
            }
        }
        result
    }

    async fn load<F: Future<Output = Result<Vec<Folder>, SourceError>> + Send>(
        &mut self,
        path: &Path,
        source: &(impl Fn(FolderId) -> F + Sync),
    ) -> Result<Listing, PickError> {
        if !self.directories.contains_key(path) {
            return Ok(Listing::Declined(Failure::Gone));
        }
        let id = self.folder(path)?;
        if self.catalog.loaded(id) {
            return Ok(Listing::Ready);
        }
        match source(id).await {
            Ok(children) => {
                let folders = self.catalog.insert(id, children)?;
                self.folder(path)?;
                self.populate(path, &folders)?;
                Ok(Listing::Ready)
            }
            Err(error) => {
                tracing::warn!(?id, ?error, "Cannot load Explorer folders");
                Ok(match error {
                    SourceError::Declined(reason) => Listing::Declined(reason),
                    SourceError::Timeout(_) => Listing::Timeout,
                    SourceError::Network(_) | SourceError::Cancelled => Listing::Network,
                })
            }
        }
    }

    async fn browse<F: Future<Output = Result<Vec<Folder>, SourceError>> + Send>(
        &mut self,
        events: impl AsyncRead + Unpin,
        mut replies: impl AsyncWrite + Unpin,
        source: &(impl Fn(FolderId) -> F + Sync),
    ) -> Result<Option<FolderId>, PickError> {
        let mut lines = BufReader::new(events).lines();
        let mut next = lines.next_line().await.map_err(PickError::Read)?;
        'events: while let Some(message) = next {
            match serde_json::from_str(&message).map_err(PickError::Decode)? {
                DialogEvent::Visit { sequence, path } => {
                    let load = self.load(&path, source);
                    tokio::pin!(load);
                    let mut waiting = false;
                    loop {
                        tokio::select! {
                            biased;
                            event = lines.next_line() => {
                                next = event.map_err(PickError::Read)?;
                                continue 'events;
                            }
                            result = &mut load => {
                                FolderUpdate { sequence, listing: result? }.send(&mut replies).await?;
                                break;
                            }
                            () = tokio::time::sleep(Duration::from_secs(1)), if !waiting => {
                                FolderUpdate { sequence, listing: Listing::Waiting }.send(&mut replies).await?;
                                waiting = true;
                            }
                        }
                    }
                }
                DialogEvent::Abandon => {}
                DialogEvent::Finish(selection) => {
                    return selection
                        .as_deref()
                        .map(|path| self.folder(path))
                        .transpose();
                }
            }
            next = lines.next_line().await.map_err(PickError::Read)?;
        }
        Err(PickError::Read(io::ErrorKind::UnexpectedEof.into()))
    }
}

fn project<T>(
    root: &Path,
    tree: Catalog,
    initial: &Path,
    visit: impl FnOnce(&mut Projection<'_>) -> Result<T, PickError>,
) -> Result<T, PickError> {
    let path = HSTRING::from(root.as_os_str());
    fs::create_dir(root).map_err(|source| MountError::Create {
        path: root.to_owned(),
        source,
    })?;
    let identity = directory::identity(root, Kind::Directory)?;
    if let Err(source) = cloud::register(&path) {
        directory::remove(root, identity)?;
        return Err(MountError::Register {
            path: root.to_owned(),
            source,
        }
        .into());
    }
    let mut projection = Projection {
        root,
        catalog: tree,
        directories: BTreeMap::from([(root.to_owned(), identity)]),
    };
    let result = projection
        .open(initial)
        .and_then(|()| visit(&mut projection));
    if let Err(error) = projection.close(identity) {
        if result.is_ok() {
            return Err(error.into());
        }
        tracing::warn!(?error, "Cannot release the project projection");
    }
    result
}

pub(super) fn choose<F: Future<Output = Result<Vec<Folder>, SourceError>> + Send>(
    root: &Path,
    tree: Catalog,
    dialog: &Dialog,
    executable: &Path,
    cancel: &CancellationToken,
    source: &(impl Fn(FolderId) -> F + Sync),
) -> Result<Option<FolderId>, PickError> {
    let Dialog::Remote { initial, .. } = dialog else {
        unreachable!("a projected directory belongs to a remote picker")
    };
    project(root, tree, initial, |projection| {
        tokio::runtime::Handle::current().block_on(desktop::run(
            dialog,
            executable,
            cancel,
            |output, input| projection.browse(output, input, source),
        ))
    })
}

#[cfg(test)]
#[path = "../tests/explorer.rs"]
mod tests;
