use desktop_service::ipc::{ScreenSession, SessionScene};
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt as _, copy, split},
    process::{Child, Command},
    time::timeout,
};

const PROGRAM: &str = if cfg!(windows) {
    "artisan-computer.exe"
} else {
    "artisan-computer"
};
const WITHHELD: [&str; 7] = [
    "ARTISAN_", "CUA_", "DYLD_", "GCONV_", "LD_", "MALLOC_", "RUST",
];
const NATIVE_WAYLAND: &str = "CUA_DRIVER_RS_ENABLE_WAYLAND";
const LEAVE: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("agents may only use an unlocked desktop someone is signed in to")]
    Closed,
    #[error("find the desktop helper's own program")]
    Here(#[source] io::Error),
    #[error("inspect {path}")]
    Inspect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} is not a program only the system can change")]
    Untrusted { path: PathBuf },
    #[error("start {path}")]
    Start {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("carry messages between Forge and the computer use helper")]
    Carry(#[source] io::Error),
    #[error("wait for the computer use helper")]
    Wait(#[source] io::Error),
    #[error("the computer use helper ended with {status}")]
    Ended { status: ExitStatus },
}

pub(super) const fn open(session: &ScreenSession) -> Result<(), AgentError> {
    match session.scene {
        SessionScene::Active { .. } => Ok(()),
        SessionScene::SignIn | SessionScene::Locked { .. } => Err(AgentError::Closed),
    }
}

#[cfg(unix)]
fn system_only(path: &Path) -> Result<bool, AgentError> {
    use std::os::unix::fs::MetadataExt as _;
    let found = std::fs::symlink_metadata(path).map_err(|source| AgentError::Inspect {
        path: path.to_owned(),
        source,
    })?;
    Ok(!found.is_symlink() && found.uid() == 0 && found.mode() & 0o022 == 0)
}

#[cfg(windows)]
fn system_only(path: &Path) -> Result<bool, AgentError> {
    std::fs::symlink_metadata(path)
        .map(|found| !found.is_symlink())
        .map_err(|source| AgentError::Inspect {
            path: path.to_owned(),
            source,
        })
}

fn beside(helper: &Path) -> Result<PathBuf, AgentError> {
    let folder = helper
        .parent()
        .expect("invariant: a running program is inside a folder");
    let program = folder.join(PROGRAM);
    for path in [folder, program.as_path()] {
        if !system_only(path)? {
            return Err(AgentError::Untrusted {
                path: path.to_owned(),
            });
        }
    }
    Ok(program)
}

fn environment(
    variables: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    variables
        .into_iter()
        .filter(|(name, _)| {
            let name = name.to_string_lossy().to_uppercase();
            !WITHHELD.iter().any(|start| name.starts_with(start))
        })
        .chain([(NATIVE_WAYLAND.into(), "1".into())])
        .collect()
}

fn start(program: &Path) -> io::Result<Child> {
    let mut command = Command::new(program);
    command
        .env_clear()
        .envs(environment(std::env::vars_os()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn()
}

async fn carry(
    stream: impl AsyncRead + AsyncWrite + Send,
    mut child: Child,
) -> Result<(), AgentError> {
    let mut orders = child
        .stdin
        .take()
        .expect("invariant: the computer use helper has piped input");
    let mut reports = child
        .stdout
        .take()
        .expect("invariant: the computer use helper has piped output");
    let (mut from_forge, mut to_forge) = split(stream);
    let carried = tokio::select! {
        forward = copy(&mut from_forge, &mut orders) => forward,
        back = copy(&mut reports, &mut to_forge) => back,
    };
    let closed = orders.shutdown().await;
    drop(orders);
    let status = if let Ok(status) = timeout(LEAVE, child.wait()).await {
        status.map_err(AgentError::Wait)?
    } else {
        child.kill().await.map_err(AgentError::Wait)?;
        child.wait().await.map_err(AgentError::Wait)?
    };
    if !status.success() {
        return Err(AgentError::Ended { status });
    }
    carried.and(closed).map_err(AgentError::Carry)
}

pub(super) fn program() -> Result<PathBuf, AgentError> {
    beside(&std::env::current_exe().map_err(AgentError::Here)?)
}

pub(super) async fn serve(
    stream: impl AsyncRead + AsyncWrite + Send,
    program: PathBuf,
) -> Result<(), AgentError> {
    let child = start(&program).map_err(|source| AgentError::Start {
        path: program,
        source,
    })?;
    carry(stream, child).await
}

#[cfg(test)]
#[path = "../../tests/shared/agent.rs"]
mod tests;
