use crate::{Failure, Folder, FolderId, Reply, Request, wire};
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
use platform::Identity;
use std::{
    collections::HashMap,
    ffi::OsString,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};
#[cfg(unix)]
use {rustix::io::Errno as Source, unix as platform};
#[cfg(windows)]
use {std::io::Error as Source, windows as platform};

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
    fn failure(&self) -> Failure {
        match self {
            Self::Gone(_) => Failure::Gone,
            Self::TooLarge(_) => Failure::TooLarge,
            Self::Encoding(_) | Self::Root { .. } => Failure::Unavailable,
            Self::Open { source, .. }
            | Self::List { source, .. }
            | Self::Inspect { source, .. } => Failure::from(source),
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
    #[error("launch folder client {program:?}")]
    Launch {
        program: OsString,
        #[source]
        source: io::Error,
    },
    #[error("wait for folder client {program:?}")]
    Wait {
        program: OsString,
        #[source]
        source: io::Error,
    },
    #[error("folder client {program:?} exited with {status}")]
    Exit {
        program: OsString,
        status: std::process::ExitStatus,
    },
    #[error("report folder request failure")]
    Report(#[source] io::Error),
}

struct Child {
    name: OsString,
    identity: Identity,
    modified: i64,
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

impl Folders {
    pub fn new(root: &Path) -> Result<Self, BrowseError> {
        #[cfg(unix)]
        let canonical = root.canonicalize();
        #[cfg(windows)]
        let canonical = std::path::absolute(root);
        let base = canonical.map_err(|source| BrowseError::Root {
            path: root.to_owned(),
            source,
        })?;
        let relative = PathBuf::new();
        let (_, identity) = platform::open(&base, &relative)?;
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
        let (fd, identity) = platform::open(&self.base, &location.relative)?;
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
        let entries = platform::children(&fd, &self.base.join(&relative), folder)?;
        let mut folders = Vec::with_capacity(entries.len());
        for Child {
            name,
            identity,
            modified,
        } in entries
        {
            let id = self.register(folder, relative.join(&name), identity)?;
            folders.push(Folder {
                id,
                name: name.to_string_lossy().into_owned(),
                modified,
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

pub fn send_to(root: &Path, command: &[OsString]) -> Result<(), ServeError> {
    use std::process::{Command, Stdio};
    let Some((program, args)) = command.split_first() else {
        return serve(root);
    };
    let mut folders = Folders::new(root)?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|source| ServeError::Launch {
            program: program.clone(),
            source,
        })?;
    let input = child
        .stdout
        .take()
        .expect("invariant: folder client stdout is piped");
    let output = child
        .stdin
        .take()
        .expect("invariant: folder client stdin is piped");
    let result = folders.serve(io::BufReader::new(input), output);
    let status = child.wait().map_err(|source| ServeError::Wait {
        program: program.clone(),
        source,
    })?;
    result?;
    if !status.success() {
        return Err(ServeError::Exit {
            program: program.clone(),
            status,
        });
    }
    Ok(())
}

impl FolderId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("invariant: 64-bit Forge targets can index any folder id")
    }
}
