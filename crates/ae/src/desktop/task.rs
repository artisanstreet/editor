use super::{ServiceError, startup};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use desktop_service::{
    ipc::{
        Access, Account, BrokerRefusal, BrokerReply, BrokerRequest, ForgeMessage, greet, receive,
        send,
    },
    platform::{Connector as _, Current, Installation, Platform as _, Service as _, ServiceStatus},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{self, Read as _},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) const COMMAND: &str = "desktop-task";
const ANSWER: Duration = Duration::from_secs(10);
const BROKER: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Program {
    path: PathBuf,
    sha256: String,
}

impl Program {
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            sha256: hex::encode(digest(path)?),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Startup {
    #[cfg(target_os = "linux")]
    Linger { user: String },
    #[cfg(any(windows, target_os = "macos"))]
    Keep(startup::Keep),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Firewall {
    Open,
    Leave,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Install {
    pub archive: Program,
    pub forge: Program,
    pub owner: String,
    pub version: String,
    pub access: Option<Access>,
    pub startup: Startup,
    pub firewall: Firewall,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Task {
    Install(Box<Install>),
    Access(Access),
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum BeforeSignIn {
    Ready,
    NewlyLingering { user: String },
    Unavailable { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Finished {
    pub before_sign_in: BeforeSignIn,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Outcome {
    Finished(Finished),
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Order {
    pub task: Task,
    pub answer: u16,
    pub token: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Answer {
    pub token: String,
    pub outcome: Outcome,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum ReadOrderError {
    #[error("the administrator step has no instructions")]
    Missing,
    #[error("read the administrator step")]
    Encoding(#[from] base64::DecodeError),
    #[error("understand the administrator step")]
    Decode(#[from] serde_json::Error),
}

impl Order {
    pub(super) fn argument(&self) -> String {
        URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(self).expect("invariant: an administrator step serializes"))
    }

    pub(super) fn parse(argument: Option<OsString>) -> Result<Self, ReadOrderError> {
        let argument = argument.ok_or(ReadOrderError::Missing)?;
        let bytes = URL_SAFE_NO_PAD.decode(argument.as_encoded_bytes())?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

#[derive(Debug, thiserror::Error)]
enum TaskError {
    #[error("{step} {}", path.display())]
    File {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} changed after you approved it", path.display())]
    Changed { path: PathBuf },
    #[error("{} is not a file the remote desktop archive may hold", path.display())]
    Unexpected { path: PathBuf },
    #[error("install the remote desktop service")]
    Install(#[source] ServiceError),
    #[error("start the remote desktop service")]
    Start(#[source] ServiceError),
    #[error("remove the remote desktop service")]
    Remove(#[source] ServiceError),
    #[error("check the remote desktop service")]
    Status(#[source] ServiceError),
    #[error("change what starts Forge before you sign in")]
    Startup(#[from] startup::StartupError),
    #[error("prepare to reach the remote desktop service")]
    Runtime(#[source] io::Error),
    #[error("save who may connect")]
    Access(#[from] AccessError),
}

#[derive(Debug, thiserror::Error)]
enum AccessError {
    #[error("connect to the remote desktop service")]
    Connect(
        #[source]
        <<Current as desktop_service::platform::Platform>::Connector as desktop_service::platform::Connector>::Error,
    ),
    #[error("greet the remote desktop service")]
    Greet(#[from] desktop_service::ipc::HandshakeError),
    #[error("ask the remote desktop service")]
    Send(#[from] desktop_service::ipc::SendError),
    #[error("hear from the remote desktop service")]
    Receive(#[from] desktop_service::ipc::ReceiveError),
    #[error(transparent)]
    Refused(#[from] BrokerRefusal),
    #[error("the remote desktop service did not answer in time")]
    Late(#[from] tokio::time::error::Elapsed),
}

fn failed(step: &'static str, path: &Path) -> impl FnOnce(io::Error) -> TaskError {
    let path = path.to_owned();
    move |source| TaskError::File { step, path, source }
}

fn digest(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hasher.finalize().into());
        }
        hasher.update(&buffer[..count]);
    }
}

fn bring(program: &Program, to: &Path) -> Result<(), TaskError> {
    let mut source = std::fs::File::open(&program.path).map_err(failed("open", &program.path))?;
    let mut target = std::fs::File::create_new(to).map_err(failed("create", to))?;
    io::copy(&mut source, &mut target).map_err(failed("copy", &program.path))?;
    target.sync_all().map_err(failed("save", to))?;
    drop(target);
    if hex::encode(digest(to).map_err(failed("read", to))?) == program.sha256 {
        Ok(())
    } else {
        Err(TaskError::Changed {
            path: program.path.clone(),
        })
    }
}

#[cfg(target_os = "macos")]
fn unpack(archive: &Path, files: &Path) -> Result<(), TaskError> {
    let status = std::process::Command::new("/usr/bin/tar")
        .arg("-xpf")
        .arg(archive)
        .arg("-C")
        .arg(files)
        .status()
        .map_err(failed("unpack", archive))?;
    if status.success() {
        Ok(())
    } else {
        Err(failed("unpack", archive)(io::Error::other(format!(
            "tar stopped with {status}"
        ))))
    }
}

#[cfg(not(target_os = "macos"))]
fn unpack(archive: &Path, files: &Path) -> Result<(), TaskError> {
    let read =
        || std::fs::File::open(archive).and_then(|file| tar::Archive::new(file).unpack(files));
    read().map_err(failed("unpack", archive))
}

fn digests(files: &Path) -> Result<BTreeMap<PathBuf, [u8; 32]>, TaskError> {
    let mut found = BTreeMap::new();
    let mut folders = vec![files.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(failed("list", &folder))? {
            let path = entry.map_err(failed("list", &folder))?.path();
            let kind = std::fs::symlink_metadata(&path)
                .map_err(failed("inspect", &path))?
                .file_type();
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                let name = path
                    .strip_prefix(files)
                    .expect("invariant: a listed file is inside its folder")
                    .to_owned();
                found.insert(name, digest(&path).map_err(failed("read", &path))?);
            } else {
                return Err(TaskError::Unexpected { path });
            }
        }
    }
    Ok(found)
}

fn closed_folder() -> Result<tempfile::TempDir, TaskError> {
    let place = startup::closed_place();
    std::fs::create_dir_all(&place).map_err(failed("create", &place))?;
    let mut folder = tempfile::Builder::new();
    folder.prefix(".artisan-desktop-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        folder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    folder
        .tempdir_in(&place)
        .map_err(failed("create a folder in", &place))
}

fn staged(archive: &Program, forge: &Program, folder: &Path) -> Result<PathBuf, TaskError> {
    let packed = folder.join(super::ARCHIVE);
    bring(archive, &packed)?;
    let files = folder.join("files");
    std::fs::create_dir(&files).map_err(failed("create", &files))?;
    unpack(&packed, &files)?;
    let name = artisan_paths::App::Forge.binary_name();
    let copy = files.join(name);
    bring(forge, &copy)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755))
            .map_err(failed("make runnable", &copy))?;
    }
    Ok(files)
}

async fn ask_broker(access: Access) -> Result<(), AccessError> {
    let mut stream = Current::connector()
        .connect()
        .await
        .map_err(AccessError::Connect)?;
    greet(&mut stream).await?;
    send(&mut stream, &BrokerRequest::SetAccess(access)).await?;
    loop {
        match receive(&mut stream).await? {
            ForgeMessage::Reply(BrokerReply::Done) => return Ok(()),
            ForgeMessage::Reply(BrokerReply::Refused(refusal)) => return Err(refusal.into()),
            ForgeMessage::Reply(BrokerReply::Leased(_)) | ForgeMessage::Event(_) => {}
        }
    }
}

fn set_access(access: Access) -> Result<(), TaskError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(TaskError::Runtime)?;
    runtime
        .block_on(async {
            tokio::time::timeout(BROKER, ask_broker(access))
                .await
                .map_err(AccessError::Late)?
        })
        .map_err(TaskError::Access)
}

fn install(order: &Install) -> Result<Finished, TaskError> {
    let folder = closed_folder()?;
    let files = staged(&order.archive, &order.forge, folder.path())?;
    let service = Current::service();
    let paused = startup::pause()?;
    let installed = digests(&files).and_then(|digests| {
        service
            .install(&Installation {
                owner: Account::new(&order.owner),
                digests,
                files,
                version: order.version.clone(),
            })
            .map_err(TaskError::Install)
    });
    if let Err(error) = installed {
        paused.resume()?;
        return Err(error);
    }
    service.start().map_err(TaskError::Start)?;
    if let Some(access) = order.access {
        set_access(access)?;
    }
    if order.firewall == Firewall::Open
        && let Err(error) = crate::firewall::open_as_administrator()
    {
        tracing::warn!(error = %diagnostics::chain(&error), "open Forge's direct ports");
    }
    let before_sign_in = match startup::register(&order.startup) {
        Ok(ready) => ready,
        Err(error) => BeforeSignIn::Unavailable {
            reason: diagnostics::chain(&error),
        },
    };
    folder
        .close()
        .map_err(failed("remove the files of", &startup::closed_place()))?;
    Ok(Finished { before_sign_in })
}

fn remove() -> Result<Finished, TaskError> {
    startup::unregister()?;
    let service = Current::service();
    if service.status().map_err(TaskError::Status)? != ServiceStatus::Missing {
        service.remove().map_err(TaskError::Remove)?;
    }
    Ok(Finished {
        before_sign_in: BeforeSignIn::Ready,
    })
}

fn carry_out(task: &Task) -> Result<Finished, TaskError> {
    match task {
        Task::Install(order) => install(order),
        Task::Access(access) => set_access(*access).map(|()| Finished {
            before_sign_in: BeforeSignIn::Ready,
        }),
        Task::Remove => remove(),
    }
}

fn reply(order: &Order, outcome: Outcome) -> io::Result<()> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, order.answer));
    let stream = TcpStream::connect_timeout(&address, ANSWER)?;
    stream.set_write_timeout(Some(ANSWER))?;
    serde_json::to_writer(
        &stream,
        &Answer {
            token: order.token.clone(),
            outcome,
        },
    )?;
    stream.shutdown(std::net::Shutdown::Write)
}

fn serve(argument: Option<OsString>) -> std::process::ExitCode {
    let order = match Order::parse(argument) {
        Ok(order) => order,
        Err(error) => {
            crate::ui::status(format_args!("error: {}", diagnostics::chain(&error)));
            return std::process::ExitCode::from(2);
        }
    };
    let (outcome, exit) = match carry_out(&order.task) {
        Ok(finished) => (Outcome::Finished(finished), std::process::ExitCode::SUCCESS),
        Err(error) => (
            Outcome::Failed {
                reason: diagnostics::chain(&error),
            },
            std::process::ExitCode::FAILURE,
        ),
    };
    if let Err(error) = reply(&order, outcome) {
        crate::ui::status(format_args!(
            "error: report the administrator step: {error}"
        ));
        return std::process::ExitCode::FAILURE;
    }
    exit
}

pub(crate) fn requested() -> Option<std::process::ExitCode> {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next()? != COMMAND {
        return None;
    }
    Some(serve(arguments.next()))
}

#[cfg(test)]
#[path = "../../tests/desktop/task.rs"]
mod tests;
