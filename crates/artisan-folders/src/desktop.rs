use crate::{
    Failure, Folder, FolderId,
    catalog::{Catalog, LookupError},
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStdin, ChildStdout, Command},
};
use tokio_util::sync::CancellationToken;

#[cfg(windows)]
use crate::explorer as platform;
#[cfg(target_os = "macos")]
use crate::finder as platform;
#[cfg(target_os = "linux")]
use crate::linux as platform;

pub(super) type Source = Box<dyn Fn(FolderId) -> Result<Vec<Folder>, SourceError> + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error(transparent)]
    Declined(#[from] Failure),
    #[error("request folders from Forge")]
    Network(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("the folder request timed out")]
    Timeout(#[source] tokio::time::error::Elapsed),
    #[error("the project picker was dismissed")]
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum PickError {
    #[error("launch the project dialog at {}", executable.display())]
    Launch {
        executable: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("encode the project dialog configuration")]
    Encode(#[source] serde_json::Error),
    #[error("configure the project folder dialog")]
    Configure(#[source] io::Error),
    #[error("cancel the project folder dialog")]
    Cancel(#[source] io::Error),
    #[error("read the project folder selection")]
    Read(#[source] io::Error),
    #[error("the project dialog exited with {0}")]
    Exit(std::process::ExitStatus),
    #[error("decode the project folder selection")]
    Decode(#[source] serde_json::Error),
    #[error("create the temporary project volume")]
    Temporary(#[source] io::Error),
    #[error("locate the temporary folder {}", path.display())]
    Locate {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("remove the empty project volume directory {}", path.display())]
    Cleanup {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the selected path {} cannot be represented as text", .0.display())]
    Encoding(PathBuf),
    #[error(transparent)]
    Mount(#[from] platform::MountError),
    #[error(transparent)]
    Lookup(#[from] LookupError),
}

#[derive(Debug, Deserialize, Serialize)]
pub enum Dialog {
    Local {
        title: String,
    },
    Remote {
        title: String,
        root: PathBuf,
        initial: PathBuf,
    },
}

impl Dialog {
    pub const SWITCH: &str = "--pick-project-folder";

    #[must_use]
    pub fn title(&self) -> &str {
        match self {
            Self::Local { title } | Self::Remote { title, .. } => title,
        }
    }
}

pub(super) async fn run<T, F: Future<Output = Result<Option<T>, PickError>>>(
    dialog: &Dialog,
    executable: &Path,
    cancel: &CancellationToken,
    exchange: impl FnOnce(ChildStdout, ChildStdin) -> F,
) -> Result<Option<T>, PickError> {
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let mut config = serde_json::to_vec(dialog).map_err(PickError::Encode)?;
    config.push(b'\n');
    let mut child = Command::new(executable)
        .arg(Dialog::SWITCH)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|source| PickError::Launch {
            executable: executable.to_owned(),
            source,
        })?;
    let mut input = child
        .stdin
        .take()
        .expect("invariant: project dialog stdin is piped");
    let output = child
        .stdout
        .take()
        .expect("invariant: project dialog stdout is piped");
    input
        .write_all(&config)
        .await
        .map_err(PickError::Configure)?;
    let selection = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            child.kill().await.map_err(PickError::Cancel)?;
            return Ok(None);
        }
        result = exchange(output, input) => result,
    };
    if selection.is_err() && child.try_wait().map_err(PickError::Read)?.is_none() {
        child.kill().await.map_err(PickError::Cancel)?;
        return selection;
    }
    let status = child.wait().await.map_err(PickError::Read)?;
    if !status.success() {
        return Err(PickError::Exit(status));
    }
    selection
}

async fn selection(
    mut output: ChildStdout,
    input: ChildStdin,
) -> Result<Option<PathBuf>, PickError> {
    drop(input);
    let mut bytes = Vec::new();
    output
        .read_to_end(&mut bytes)
        .await
        .map_err(PickError::Read)?;
    serde_json::from_slice(&bytes).map_err(PickError::Decode)
}

pub async fn pick_local(executable: &Path, name: &str) -> Result<Option<String>, PickError> {
    let dialog = Dialog::Local { title: title(name) };
    let folder = run(&dialog, executable, &CancellationToken::new(), selection).await?;
    folder
        .map(|path| {
            path.into_os_string()
                .into_string()
                .map_err(|os| PickError::Encoding(PathBuf::from(os)))
        })
        .transpose()
}

fn title(name: &str) -> String {
    format!("Choose a project on {name}")
}

fn label(name: &str) -> String {
    let name: String = name
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(48)
        .collect();
    if name.is_empty() {
        return "Artisan".to_owned();
    }
    crate::names::windows_name(&name)
}

pub fn pick_remote<F: Future<Output = Result<Vec<Folder>, SourceError>> + Send>(
    executable: &Path,
    name: &str,
    home: &[Folder],
    source: impl Fn(FolderId) -> F + Send + Sync + 'static,
    cancel: &CancellationToken,
) -> Result<Option<FolderId>, PickError> {
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let label = label(name);
    let mut temporary = tempfile::Builder::new();
    temporary.prefix("Artisan-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let holder = temporary.tempdir().map_err(PickError::Temporary)?;
    #[cfg(unix)]
    let path = holder.path().canonicalize();
    #[cfg(windows)]
    let path = std::path::absolute(holder.path());
    let path = path.map_err(|source| PickError::Locate {
        path: holder.path().to_owned(),
        source,
    })?;
    let root = path.join(&label);
    let runtime = tokio::runtime::Handle::current();
    let source = Arc::new(source);
    let blocking = Arc::clone(&source);
    let mut tree = Catalog::new(
        Box::new(move |id| runtime.block_on(blocking(id))),
        label.clone(),
    );
    let initial = tree.initial(&root, home)?;
    let request = Dialog::Remote {
        title: title(&label),
        root: root.clone(),
        initial,
    };
    let directory = holder.keep();
    #[cfg(windows)]
    let result = platform::choose(&root, tree, &request, executable, cancel, &*source);
    #[cfg(unix)]
    let result = platform::project(&root, tree, |catalog| {
        select(executable, &root, catalog, &request, cancel)
    });
    if let Err(source) = std::fs::remove_dir(&directory) {
        let error = PickError::Cleanup {
            path: directory,
            source,
        };
        if result.is_ok() {
            return Err(error);
        }
        tracing::warn!(%error, "Could not remove project volume directory");
    }
    result
}

#[cfg(unix)]
fn select(
    executable: &Path,
    root: &Path,
    catalog: &std::sync::Mutex<Catalog>,
    dialog: &Dialog,
    cancel: &CancellationToken,
) -> Result<Option<FolderId>, PickError> {
    let selected =
        tokio::runtime::Handle::current().block_on(run(dialog, executable, cancel, selection))?;
    selected
        .map(|path| {
            let mut catalog = catalog
                .lock()
                .expect("invariant: the projection catalog is intact");
            catalog.select(root, &path).map_err(PickError::Lookup)
        })
        .transpose()
}

#[cfg(test)]
#[path = "../tests/desktop.rs"]
mod tests;
