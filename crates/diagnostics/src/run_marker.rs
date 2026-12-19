use artisan_paths::App;
use serde::{Deserialize, Serialize};
use std::fs::{File, TryLockError};
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedRun {
    pub version: String,
    pub pid: u32,
    pub started_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum RunMarkerError {
    #[error("create the run folder {path}")]
    CreateFolder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("list the runs in {path}")]
    List {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("open the run marker {path}")]
    Open {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("lock the run marker {path}")]
    Lock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("encode the run marker {path}")]
    Encode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("write the run marker {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("remove the run marker {path}")]
    Remove {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug)]
pub struct RunMarker {
    path: PathBuf,
    _locked: File,
}

impl RunMarker {
    fn folder(data: &Path, app: App) -> PathBuf {
        data.join("runs").join(app.id())
    }

    pub fn begin(
        data: &Path,
        app: App,
        version: &str,
        started_ms: u64,
    ) -> Result<Self, RunMarkerError> {
        let folder = Self::folder(data, app);
        std::fs::create_dir_all(&folder).map_err(|source| RunMarkerError::CreateFolder {
            path: folder.clone(),
            source,
        })?;
        let run = EndedRun {
            version: version.to_owned(),
            pid: std::process::id(),
            started_ms,
        };
        let path = folder.join(format!("{started_ms}-{}.json", run.pid));
        let starting = path.with_extension("starting");
        let failed = |source| RunMarkerError::Write {
            path: starting.clone(),
            source,
        };
        let text = serde_json::to_vec(&run).map_err(|source| RunMarkerError::Encode {
            path: starting.clone(),
            source,
        })?;
        let mut file = File::create(&starting).map_err(failed)?;
        file.write_all(&text).map_err(failed)?;
        file.lock().map_err(|source| RunMarkerError::Lock {
            path: starting.clone(),
            source,
        })?;
        std::fs::rename(&starting, &path).map_err(failed)?;
        Ok(Self {
            path,
            _locked: file,
        })
    }

    pub fn take_ended(data: &Path, app: App) -> Result<Vec<EndedRun>, RunMarkerError> {
        let folder = Self::folder(data, app);
        let listed = |source| RunMarkerError::List {
            path: folder.clone(),
            source,
        };
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(listed(error)),
        };
        let mut ended = Vec::new();
        for entry in entries {
            let path = entry.map_err(listed)?.path();
            if path.extension().is_some_and(|kind| kind == "json")
                && let Some(run) = Self::take(&path)?
            {
                ended.push(run);
            }
        }
        Ok(ended)
    }

    fn take(path: &Path) -> Result<Option<EndedRun>, RunMarkerError> {
        let file = match File::options().read(true).write(true).open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(RunMarkerError::Open {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(source)) => {
                return Err(RunMarkerError::Lock {
                    path: path.to_owned(),
                    source,
                });
            }
        }
        let run = serde_json::from_reader(&file);
        std::fs::remove_file(path).map_err(|source| RunMarkerError::Remove {
            path: path.to_owned(),
            source,
        })?;
        match run {
            Ok(run) => Ok(Some(run)),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "dropped an unreadable run marker");
                Ok(None)
            }
        }
    }
}

impl Drop for RunMarker {
    fn drop(&mut self) {
        if let Err(source) = std::fs::remove_file(&self.path) {
            let error = RunMarkerError::Remove {
                path: self.path.clone(),
                source,
            };
            tracing::warn!(error = %crate::chain(&error), "this run will look like it ended early");
        }
    }
}
