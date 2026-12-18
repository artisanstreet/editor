use crate::frames::Frames;
use artisan_paths::App;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const LONGEST_PATH: usize = 200;
const LONGEST_MODULE: usize = 80;
const MOST_FRAMES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashRecord {
    pub version: String,
    pub pid: u32,
    pub at_ms: u64,
    pub location: String,
    pub frames: Vec<RecordedFrame>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedFrame {
    pub module: String,
    pub offset: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum CrashRecordError {
    #[error("create the crash record folder {path}")]
    CreateFolder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("list the crash records in {path}")]
    List {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("encode the crash record {path}")]
    Encode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("decode the crash record {path}")]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("write the crash record {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the crash record {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("remove the crash record {path}")]
    Remove {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[must_use]
pub fn source_path(file: &str) -> String {
    let file = file.replace('\\', "/");
    let dependency = ["/registry/src/", "/git/checkouts/", "/rustc/"]
        .into_iter()
        .find_map(|root| file.split_once(root))
        .and_then(|(_, inside)| inside.split_once('/'))
        .map(|(_, path)| path);
    let absolute = file.starts_with('/') || file.contains(':');
    let shown = match dependency {
        Some(path) => path,
        None if absolute => file.rsplit('/').next().unwrap_or("unknown"),
        None => &file,
    };
    plain(shown, LONGEST_PATH, |letter| letter == '/')
}

fn plain(text: &str, longest: usize, extra: impl Fn(char) -> bool) -> String {
    text.chars()
        .take(longest)
        .map(|letter| {
            let allowed =
                letter.is_ascii_alphanumeric() || "_.+-".contains(letter) || extra(letter);
            if allowed { letter } else { '_' }
        })
        .collect()
}

impl CrashRecord {
    pub(crate) fn folder(data: &Path, app: App) -> PathBuf {
        data.join("crash-records").join(app.id())
    }

    pub(crate) fn new(
        version: &str,
        location: Option<&std::panic::Location<'_>>,
        frames: &Frames,
        at_ms: u64,
    ) -> Self {
        Self {
            version: version.to_owned(),
            pid: std::process::id(),
            at_ms,
            location: location.map_or_else(
                || "unknown:0:0".to_owned(),
                |at| format!("{}:{}:{}", source_path(at.file()), at.line(), at.column()),
            ),
            frames: frames
                .offsets()
                .take(MOST_FRAMES)
                .map(|(module, offset)| RecordedFrame {
                    module: plain(
                        module.rsplit(['/', '\\']).next().unwrap_or("unknown"),
                        LONGEST_MODULE,
                        |_| false,
                    ),
                    offset,
                })
                .collect(),
        }
    }

    pub(crate) fn write(&self, folder: &Path) -> Result<(), CrashRecordError> {
        std::fs::create_dir_all(folder).map_err(|source| CrashRecordError::CreateFolder {
            path: folder.to_owned(),
            source,
        })?;
        let path = folder.join(format!("{}-{}.json", self.at_ms, self.pid));
        let text = serde_json::to_vec(self).map_err(|source| CrashRecordError::Encode {
            path: path.clone(),
            source,
        })?;
        std::fs::write(&path, text).map_err(|source| CrashRecordError::Write { path, source })
    }

    pub fn take_all(data: &Path, app: App) -> Result<Vec<Self>, CrashRecordError> {
        let folder = Self::folder(data, app);
        let listed = |source| CrashRecordError::List {
            path: folder.clone(),
            source,
        };
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(listed(error)),
        };
        let mut records = Vec::new();
        for entry in entries {
            let path = entry.map_err(listed)?.path();
            let text = std::fs::read(&path).map_err(|source| CrashRecordError::Read {
                path: path.clone(),
                source,
            })?;
            std::fs::remove_file(&path).map_err(|source| CrashRecordError::Remove {
                path: path.clone(),
                source,
            })?;
            match serde_json::from_slice(&text) {
                Ok(record) => records.push(record),
                Err(source) => tracing::warn!(
                    error = %crate::chain(&CrashRecordError::Decode { path, source }),
                    "dropped a crash record cut short by the crash"
                ),
            }
        }
        Ok(records)
    }
}
