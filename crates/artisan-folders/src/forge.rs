use crate::{Failure, Folder, FolderId, Opened, Root, SessionId};
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
use platform::Identity;
use std::{
    collections::HashMap,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
#[cfg(unix)]
use {rustix::io::Errno as Source, unix as platform};
#[cfg(windows)]
use {std::io::Error as Source, windows as platform};

const MAX_LISTING: usize = 32_768;
const MAX_FOLDERS: usize = 131_072;
const MAX_PATH_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum BrowseError {
    #[cfg(windows)]
    #[error("enumerate drive letters")]
    Drives(#[source] io::Error),
    #[error("resolve root {}", path.display())]
    Root {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("open folder {}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: Source,
    },
    #[error("inspect folder {}", path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: Source,
    },
    #[error("enumerate folder {}", path.display())]
    List {
        path: PathBuf,
        #[source]
        source: Source,
    },
    #[error("missing or replaced folder {0:?}")]
    Gone(FolderId),
    #[error("too many directories browsing {0:?}")]
    TooLarge(FolderId),
    #[error("folder {0:?} has a non-UTF-8 path")]
    Encoding(FolderId),
}

impl BrowseError {
    #[must_use]
    pub fn failure(&self) -> Failure {
        match self {
            #[cfg(windows)]
            Self::Drives(source) => Failure::from(source),
            Self::Gone(_) => Failure::Gone,
            Self::TooLarge(_) => Failure::TooLarge,
            Self::Encoding(_) | Self::Root { .. } => Failure::Unavailable,
            Self::Open { source, .. }
            | Self::List { source, .. }
            | Self::Inspect { source, .. } => Failure::from(source),
        }
    }
}

#[derive(Debug)]
struct Child {
    name: OsString,
    identity: Identity,
    modified: i64,
}

#[derive(Clone, Debug)]
enum Location {
    #[cfg(windows)]
    Drives,
    Directory {
        path: PathBuf,
        identity: Identity,
    },
}

#[derive(Debug)]
pub struct Folders(Mutex<Registry>);

#[derive(Debug)]
struct Registry {
    locations: Vec<Location>,
    ids: HashMap<PathBuf, FolderId>,
    path_bytes: usize,
}

impl Folders {
    fn rooted(root: Location) -> Self {
        Self(Mutex::new(Registry {
            locations: vec![root],
            ids: HashMap::new(),
            path_bytes: 0,
        }))
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.0.lock().expect("invariant: folder registry is intact")
    }

    pub fn new(root: &Path) -> Result<Self, BrowseError> {
        #[cfg(unix)]
        let canonical = root.canonicalize();
        #[cfg(windows)]
        let canonical = std::path::absolute(root);
        let path = canonical.map_err(|source| BrowseError::Root {
            path: root.to_owned(),
            source,
        })?;
        let (_, identity) = platform::open(&path, Path::new(""))?;
        Ok(Self::rooted(Location::Directory { path, identity }))
    }

    pub fn computer(home: &Path) -> Result<(Self, Opened), BrowseError> {
        #[cfg(unix)]
        let canonical = home.canonicalize();
        #[cfg(windows)]
        let canonical = std::path::absolute(home);
        let home = canonical.map_err(|source| BrowseError::Root {
            path: home.to_owned(),
            source,
        })?;
        let mut ancestors = home.ancestors().collect::<Vec<_>>();
        let volume = ancestors
            .pop()
            .expect("invariant: a path is its own ancestor");
        let mut trail = Vec::new();
        #[cfg(unix)]
        let (source, root) = (Self::new(volume)?, Root::Directory);
        #[cfg(windows)]
        let (source, root) = {
            let source = Self::rooted(Location::Drives);
            trail.push(source.drive(volume)?);
            (source, Root::Drives)
        };
        for path in ancestors.into_iter().rev() {
            let (_, identity) = open(path)?;
            let parent = trail
                .last()
                .map_or(FolderId::ROOT, |folder: &Folder| folder.id);
            let id = source
                .registry()
                .register(parent, path.to_owned(), identity)?;
            let name = path
                .file_name()
                .expect("invariant: non-root ancestors have a name");
            trail.push(Folder {
                id,
                name: name.to_string_lossy().into_owned(),
                modified: 0,
            });
        }
        Ok((
            source,
            Opened {
                session: SessionId::fresh(),
                root,
                home: trail,
            },
        ))
    }

    #[cfg(windows)]
    fn drive(&self, path: &Path) -> Result<Folder, BrowseError> {
        let (_, identity) = platform::open(path, Path::new(""))?;
        let id = self
            .registry()
            .register(FolderId::ROOT, path.to_owned(), identity)?;
        let name = path
            .to_string_lossy()
            .trim_end_matches([':', '\\'])
            .to_owned();
        Ok(Folder {
            id,
            name,
            modified: 0,
        })
    }

    fn directory(&self, folder: FolderId) -> Result<(PathBuf, platform::Directory), BrowseError> {
        let location = self.registry().locations.get(folder.index()).cloned();
        match location {
            Some(Location::Directory { path, identity }) => {
                let (fd, current) = open(&path)?;
                if current != identity {
                    return Err(BrowseError::Gone(folder));
                }
                Ok((path, fd))
            }
            #[cfg(windows)]
            Some(Location::Drives) => Err(BrowseError::Gone(folder)),
            None => Err(BrowseError::Gone(folder)),
        }
    }

    pub fn resolve(&self, folder: FolderId) -> Result<String, BrowseError> {
        let (path, _directory) = self.directory(folder)?;
        path.to_str()
            .map(str::to_owned)
            .ok_or(BrowseError::Encoding(folder))
    }

    pub fn list(&self, folder: FolderId) -> Result<Vec<Folder>, BrowseError> {
        #[cfg(windows)]
        if folder == FolderId::ROOT && matches!(self.registry().locations[0], Location::Drives) {
            let mut drives = Vec::new();
            for volume in windows::drives()? {
                match self.drive(&volume) {
                    Ok(drive) => drives.push(drive),
                    Err(error @ BrowseError::Open { .. }) => {
                        tracing::debug!(?error, "Skipping inaccessible volume");
                    }
                    Err(error) => return Err(error),
                }
            }
            return Ok(drives);
        }
        let (parent, fd) = self.directory(folder)?;
        let entries = platform::children(&fd, &parent, folder)?;
        let mut folders = Vec::with_capacity(entries.len());
        let mut registry = self.registry();
        for Child {
            name,
            identity,
            modified,
        } in entries
        {
            let id = registry.register(folder, parent.join(&name), identity)?;
            folders.push(Folder {
                id,
                name: name.to_string_lossy().into_owned(),
                modified,
            });
        }
        drop(registry);
        folders.sort_by_cached_key(|folder| (folder.name.to_lowercase(), folder.id.0));
        Ok(folders)
    }
}

impl Registry {
    fn register(
        &mut self,
        parent: FolderId,
        path: PathBuf,
        identity: Identity,
    ) -> Result<FolderId, BrowseError> {
        if let Some(&id) = self.ids.get(&path)
            && matches!(self.locations[id.index()], Location::Directory { identity: known, .. } if known == identity)
        {
            return Ok(id);
        }
        let bytes = self.path_bytes.saturating_add(path.as_os_str().len());
        if self.locations.len() == MAX_FOLDERS || bytes > MAX_PATH_BYTES {
            return Err(BrowseError::TooLarge(parent));
        }
        self.path_bytes = bytes;
        let id = FolderId(self.locations.len() as u64);
        self.ids.insert(path.clone(), id);
        self.locations.push(Location::Directory { path, identity });
        Ok(id)
    }
}

fn open(path: &Path) -> Result<(platform::Directory, Identity), BrowseError> {
    let root = path
        .ancestors()
        .last()
        .expect("invariant: an absolute directory has a root");
    let relative = path
        .strip_prefix(root)
        .expect("invariant: the volume contains its descendants");
    platform::open(root, relative)
}
impl FolderId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("invariant: 64-bit Forge targets can index any folder id")
    }
}
