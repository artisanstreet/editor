use crate::{Failure, Folder, FolderId, Reply, Request, wire};
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat},
    io::Errno,
};
use std::{
    collections::HashMap,
    ffi::OsStr,
    io::{self, BufRead, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const MAX_LISTING: usize = 32_768;
const MAX_FOLDERS: usize = 262_144;

#[derive(Debug, thiserror::Error)]
pub enum BrowseError {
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
        source: Errno,
    },
    #[error("inspect folder {}", path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: Errno,
    },
    #[error("enumerate folder {}", path.display())]
    List {
        path: PathBuf,
        #[source]
        source: Errno,
    },
    #[error("missing or replaced folder {0:?}")]
    Gone(FolderId),
    #[error("too many directories browsing {0:?}")]
    TooLarge(FolderId),
    #[error("folder {0:?} has a non-UTF-8 path")]
    Encoding(FolderId),
}

impl BrowseError {
    fn failure(&self) -> Failure {
        match self {
            Self::Gone(_) => Failure::Gone,
            Self::TooLarge(_) => Failure::TooLarge,
            Self::Encoding(_) | Self::Root { .. } => Failure::Unavailable,
            Self::Open { source, .. }
            | Self::List { source, .. }
            | Self::Inspect { source, .. } => match *source {
                Errno::NOENT | Errno::NOTDIR | Errno::LOOP => Failure::Gone,
                Errno::ACCESS | Errno::PERM => Failure::Denied,
                _ => Failure::Unavailable,
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error(transparent)]
    Start(#[from] BrowseError),
    #[error(transparent)]
    Request(#[from] wire::ReadError),
    #[error(transparent)]
    Reply(#[from] wire::SendError),
    #[error("report folder request failure")]
    Report(#[source] io::Error),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    device: fs::Dev,
    inode: u64,
}

impl From<&Stat> for Identity {
    fn from(stat: &Stat) -> Self {
        Self {
            device: stat.st_dev,
            inode: stat.st_ino,
        }
    }
}

#[derive(Debug)]
struct Location {
    relative: PathBuf,
    identity: Identity,
}

#[derive(Debug)]
pub struct Folders {
    base: PathBuf,
    locations: Vec<Location>,
    ids: HashMap<PathBuf, FolderId>,
}

fn open_flags() -> OFlags {
    OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW
}

fn open(base: &Path, relative: &Path) -> Result<(OwnedFd, Identity), BrowseError> {
    let mut fd =
        fs::open(base, open_flags(), Mode::empty()).map_err(|source| BrowseError::Open {
            path: base.to_owned(),
            source,
        })?;
    for name in relative {
        fd = fs::openat(&fd, name, open_flags(), Mode::empty()).map_err(|source| {
            BrowseError::Open {
                path: base.join(relative),
                source,
            }
        })?;
    }
    let stat = fs::fstat(&fd).map_err(|source| BrowseError::Inspect {
        path: base.join(relative),
        source,
    })?;
    Ok((fd, Identity::from(&stat)))
}

impl Folders {
    pub fn new(root: &Path) -> Result<Self, BrowseError> {
        let base = root.canonicalize().map_err(|source| BrowseError::Root {
            path: root.to_owned(),
            source,
        })?;
        let relative = PathBuf::new();
        let (_, identity) = open(&base, &relative)?;
        Ok(Self {
            base,
            locations: vec![Location { relative, identity }],
            ids: HashMap::new(),
        })
    }

    fn register(
        &mut self,
        parent: FolderId,
        relative: PathBuf,
        identity: Identity,
    ) -> Result<FolderId, BrowseError> {
        if let Some(&id) = self.ids.get(&relative)
            && self.locations[id.index()].identity == identity
        {
            return Ok(id);
        }
        if self.locations.len() == MAX_FOLDERS {
            return Err(BrowseError::TooLarge(parent));
        }
        let id = FolderId(self.locations.len() as u64);
        self.ids.insert(relative.clone(), id);
        self.locations.push(Location { relative, identity });
        Ok(id)
    }

    pub fn answer(&mut self, request: Request) -> Result<Reply, BrowseError> {
        let (Request::List { folder } | Request::Resolve { folder }) = request;
        let location = self
            .locations
            .get(folder.index())
            .ok_or(BrowseError::Gone(folder))?;
        let (fd, identity) = open(&self.base, &location.relative)?;
        if identity != location.identity {
            return Err(BrowseError::Gone(folder));
        }
        if matches!(request, Request::Resolve { .. }) {
            let path = self
                .base
                .join(&location.relative)
                .into_os_string()
                .into_string();
            return match path {
                Ok(path) => Ok(Reply::Selected { path }),
                Err(_) => Err(BrowseError::Encoding(folder)),
            };
        }
        let relative = location.relative.clone();
        let list_error = |source| BrowseError::List {
            path: self.base.join(&relative),
            source,
        };
        let entries = Dir::read_from(&fd).map_err(list_error)?;
        let mut folders = Vec::new();
        for result in entries {
            let entry = result.map_err(|source| BrowseError::List {
                path: self.base.join(&relative),
                source,
            })?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name.as_bytes().starts_with(b".")
                || !matches!(entry.file_type(), FileType::Directory | FileType::Unknown)
            {
                continue;
            }
            let stat = match fs::statat(&fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(Errno::NOENT) => continue,
                Err(source) => {
                    return Err(BrowseError::Inspect {
                        path: self.base.join(&relative).join(name),
                        source,
                    });
                }
            };
            if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
                continue;
            }
            if folders.len() == MAX_LISTING {
                return Err(BrowseError::TooLarge(folder));
            }
            let id = self.register(folder, relative.join(name), Identity::from(&stat))?;
            folders.push(Folder {
                id,
                name: name.to_string_lossy().into_owned(),
                modified: stat.st_mtime,
            });
        }
        folders.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.id.0.cmp(&b.id.0)));
        Ok(Reply::Listing { folders })
    }

    pub fn serve(
        &mut self,
        mut input: impl BufRead,
        mut output: impl Write,
    ) -> Result<(), ServeError> {
        while let Some(request) = wire::receive(&mut input)? {
            let reply = match self.answer(request) {
                Ok(reply) => reply,
                Err(error) => {
                    writeln!(io::stderr(), "{error:?}").map_err(ServeError::Report)?;
                    Reply::Failed {
                        error: error.failure(),
                    }
                }
            };
            match wire::send(&mut output, &reply) {
                Ok(()) => {}
                Err(wire::SendError::TooLarge) => wire::send(
                    &mut output,
                    &Reply::Failed {
                        error: Failure::TooLarge,
                    },
                )?,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

pub fn serve(root: &Path) -> Result<(), ServeError> {
    Folders::new(root)?.serve(io::stdin().lock(), io::stdout().lock())
}

impl FolderId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("invariant: 64-bit Forge targets can index any folder id")
    }
}
