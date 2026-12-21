use crate::Hub;
use crate::beneath::{self, Directory, Placed};
use artisan_api::ProjectId;
use artisan_api::daemon::workspace::{NOTE_BYTES, NOTE_LIMIT, Name, Request, Response};
use sha2::{Digest as _, Sha256};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error(transparent)]
    Project(#[from] forge_store::ReadProjectError),
    #[error("Project {project} is no longer available.")]
    Removed { project: ProjectId },
    #[error("open the local workspace for {project}")]
    Task {
        project: ProjectId,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("prepare workspace {}",path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Directory(#[from] beneath::OpenRootError),
    #[error("list notes in {}",path.display())]
    List {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Note {} is missing.",name.as_str())]
    Missing { name: Name },
    #[error("Workspace notes must each fit in 32 KiB.")]
    TooLarge,
    #[error("This workspace already has {NOTE_LIMIT} notes.")]
    Full,
    #[error(transparent)]
    Open(#[from] beneath::OpenBeneathError),
    #[error("read note {}",path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} is not a regular workspace note",path.display())]
    NotNote { path: PathBuf },
    #[error("save note {}",path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("replace note {}",path.display())]
    Replace {
        path: PathBuf,
        #[source]
        source: tempfile::PersistError,
    },
    #[error("delete note {}",path.display())]
    Delete {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl WorkspaceError {
    #[must_use]
    pub const fn refused(&self) -> bool {
        matches!(
            self,
            Self::Full
                | Self::TooLarge
                | Self::Missing { .. }
                | Self::Removed { .. }
                | Self::NotNote { .. }
        )
    }
}

fn folder(path: &Path) -> Result<Directory, WorkspaceError> {
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt as _;
        let mut private = builder;
        private.mode(0o700);
        private
    };
    match builder.create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(source) => {
            return Err(WorkspaceError::Create {
                path: path.to_owned(),
                source,
            });
        }
    }
    Ok(Directory::open(path)?)
}

struct Workspace {
    path: PathBuf,
    directory: Directory,
}

impl Workspace {
    fn open(data: &Path, project: &ProjectId) -> Result<Self, WorkspaceError> {
        let key = hex::encode(Sha256::digest(project.as_str().as_bytes()));
        let data = data
            .canonicalize()
            .map_err(|source| WorkspaceError::Create {
                path: data.to_owned(),
                source,
            })?;
        let base = data.join("daemon");
        let root = folder(&base)?;
        let path = base.join(key);
        let directory = folder(&path)?;
        root.confirm(&base)?;
        Ok(Self { path, directory })
    }

    fn notes(&self) -> Result<Vec<Name>, WorkspaceError> {
        let error = |source| WorkspaceError::List {
            path: self.path.clone(),
            source,
        };
        self.directory.confirm(&self.path)?;
        let mut notes = Vec::new();
        for entry in std::fs::read_dir(&self.path).map_err(error)? {
            let entry = entry.map_err(error)?;
            let filename = entry.file_name();
            if let Some(stem) = filename
                .to_str()
                .and_then(|file| file.strip_prefix("note-"))
                .and_then(|file| file.strip_suffix(".md"))
                && let Ok(name) = Name::try_from(stem.to_owned())
                && entry.file_type().map_err(error)?.is_file()
            {
                notes.push(name);
            }
        }
        self.directory.confirm(&self.path)?;
        notes.sort();
        Ok(notes)
    }

    fn read(&self, name: Name) -> Result<Response, WorkspaceError> {
        if !self.notes()?.contains(&name) {
            return Err(WorkspaceError::Missing { name });
        }
        let path = self.path.join(name.filename());
        let Placed::Beneath(relative) = beneath::place(&path, &[&self.path]) else {
            unreachable!("invariant: note {} is a single filename", path.display());
        };
        let file = beneath::open_file(&self.directory, &relative)?;
        let error = |source| WorkspaceError::Read {
            path: path.clone(),
            source,
        };
        let meta = file.metadata().map_err(error)?;
        if !meta.is_file() {
            return Err(WorkspaceError::NotNote { path });
        }
        if meta.len() > NOTE_BYTES as u64 {
            return Err(WorkspaceError::TooLarge);
        }
        let mut text = String::new();
        file.take(NOTE_BYTES as u64 + 1)
            .read_to_string(&mut text)
            .map_err(error)?;
        if text.len() > NOTE_BYTES {
            return Err(WorkspaceError::TooLarge);
        }
        Ok(Response::Note { path, name, text })
    }

    fn write(&self, name: Name, text: String) -> Result<Response, WorkspaceError> {
        if text.len() > NOTE_BYTES {
            return Err(WorkspaceError::TooLarge);
        }
        let notes = self.notes()?;
        if notes.len() >= NOTE_LIMIT && !notes.contains(&name) {
            return Err(WorkspaceError::Full);
        }
        let path = self.path.join(name.filename());
        let error = |source| WorkspaceError::Write {
            path: path.clone(),
            source,
        };
        let mut file = tempfile::NamedTempFile::new_in(&self.path).map_err(error)?;
        self.directory.confirm(&self.path)?;
        file.write_all(text.as_bytes()).map_err(error)?;
        file.as_file().sync_all().map_err(error)?;
        self.directory.confirm(&self.path)?;
        file.persist(&path)
            .map_err(|source| WorkspaceError::Replace {
                path: path.clone(),
                source,
            })?;
        Ok(Response::Note { path, name, text })
    }

    fn delete(&self, name: &Name) -> Result<(), WorkspaceError> {
        let path = self.path.join(name.filename());
        self.directory.confirm(&self.path)?;
        std::fs::remove_file(&path).map_err(|source| WorkspaceError::Delete { path, source })
    }

    fn apply(self, request: Request) -> Result<Response, WorkspaceError> {
        match request {
            Request::Read { name } => return self.read(name),
            Request::Write { name, text } => return self.write(name, text),
            Request::List => {}
            Request::Delete { name } => {
                if !self.notes()?.contains(&name) {
                    return Err(WorkspaceError::Missing { name });
                }
                self.delete(&name)?;
            }
            Request::Clear => {
                for name in self.notes()? {
                    self.delete(&name)?;
                }
            }
        }
        let notes = self.notes()?;
        Ok(Response::Contents {
            folder: self.path,
            notes,
        })
    }
}

impl Hub {
    pub async fn daemon_workspace(
        &self,
        id: &ProjectId,
        request: Request,
    ) -> Result<Response, WorkspaceError> {
        if self
            .store()
            .project(id)
            .await?
            .is_none_or(|project| project.removed)
        {
            return Err(WorkspaceError::Removed {
                project: id.clone(),
            });
        }
        let data = self.data_dir().to_owned();
        let project = id.clone();
        let _exclusive = self.inner.notes.lock().await;
        tokio::task::spawn_blocking(move || Workspace::open(&data, &project)?.apply(request))
            .await
            .map_err(|source| WorkspaceError::Task {
                project: id.clone(),
                source,
            })?
    }
}
