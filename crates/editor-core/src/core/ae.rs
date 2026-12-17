#[cfg(not(target_arch = "wasm32"))]
use crate::core::runtime::AbortOnDropHandle;
use futures::future::BoxFuture;
use std::sync::Arc;

pub trait RunAe: Send + Sync {
    fn run(&self, args: Vec<String>) -> BoxFuture<'static, Result<String, AeError>>;
    fn detach(&self, args: Vec<String>) -> Result<(), AeError>;
}

#[derive(Clone)]
pub struct Ae(Arc<dyn RunAe>);

#[derive(Debug, Clone, Copy)]
pub struct InstalledAe;

impl RunAe for InstalledAe {
    fn run(&self, args: Vec<String>) -> BoxFuture<'static, Result<String, AeError>> {
        Box::pin(installed(args))
    }
    fn detach(&self, args: Vec<String>) -> Result<(), AeError> {
        detach_installed(args)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AeError {
    #[cfg(target_arch = "wasm32")]
    #[error("local Forge command `ae {command}` is unavailable in the browser")]
    Browser { command: String },
    #[error("locate the installed `ae`")]
    Locate(#[source] artisan_paths::RootError),
    #[error("run {path} (install Artisan with `ae services install`)")]
    Run {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the `ae {command}` task stopped")]
    Task {
        command: String,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("`ae {command}` failed: {detail}")]
    Failed { command: String, detail: String },
}

impl Ae {
    pub fn new(runner: impl RunAe + 'static) -> Self {
        Self(Arc::new(runner))
    }
    pub(crate) async fn run(&self, args: &[&str]) -> Result<String, AeError> {
        self.0
            .run(args.iter().map(|arg| (*arg).to_owned()).collect())
            .await
    }
    pub(crate) fn detach(&self, args: &[&str]) -> Result<(), AeError> {
        self.0
            .detach(args.iter().map(|arg| (*arg).to_owned()).collect())
    }
}

#[cfg(target_arch = "wasm32")]
async fn installed(args: Vec<String>) -> Result<String, AeError> {
    Err(AeError::Browser {
        command: args.join(" "),
    })
}

#[cfg(target_arch = "wasm32")]
fn detach_installed(args: Vec<String>) -> Result<(), AeError> {
    Err(AeError::Browser {
        command: args.join(" "),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn detach_installed(args: Vec<String>) -> Result<(), AeError> {
    let path = artisan_paths::App::Ae.binary().map_err(AeError::Locate)?;
    let mut command = std::process::Command::new(&path);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command
        .spawn()
        .map(drop)
        .map_err(|source| AeError::Run { path, source })
}

#[cfg(not(target_arch = "wasm32"))]
async fn installed(args: Vec<String>) -> Result<String, AeError> {
    let path = artisan_paths::App::Ae.binary().map_err(AeError::Locate)?;
    let command_line = args.join(" ");
    let mut command = tokio::process::Command::new(&path);
    command.args(&args).kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = AbortOnDropHandle::new(
        crate::core::runtime::runtime().spawn(async move { command.output().await }),
    )
    .await
    .map_err(|source| AeError::Task {
        command: command_line.clone(),
        source,
    })?
    .map_err(|source| AeError::Run { path, source })?;
    if !output.status.success() {
        return Err(AeError::Failed {
            command: command_line,
            detail: failure_detail(&String::from_utf8_lossy(&output.stderr)).to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(not(target_arch = "wasm32"))]
#[must_use]
fn failure_detail(stderr: &str) -> &str {
    let lines = || {
        stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
    };
    lines()
        .find_map(|line| line.strip_prefix("error:"))
        .or_else(|| lines().next_back())
        .map_or("no message", str::trim)
}

impl std::fmt::Debug for Ae {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ae")
    }
}

#[cfg(test)]
#[path = "../../tests/core/ae.rs"]
mod tests;
