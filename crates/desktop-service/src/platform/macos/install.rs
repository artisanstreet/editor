use super::{
    console::{ConsoleError, signed_in_accounts},
    identity::{IdentityError, Requirement},
    logs, places,
};
use crate::{
    broker::{
        LoadSettingsError, SaveSettingsError, Settings,
        admission::{Digest, Installed, RecordError, digest},
    },
    ipc::{Access, Account},
    platform::{Installation, Service, ServiceStatus},
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::File,
    io,
    os::unix::{
        fs::{MetadataExt as _, PermissionsExt as _},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    time::Duration,
};

const LAUNCHCTL: &str = "/bin/launchctl";
const PATIENCE: u32 = 100;
const PAUSE: Duration = Duration::from_millis(100);

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("{step} {path}")]
    File {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("start {tool}")]
    Start {
        tool: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("{tool} ended with {status}: {output}")]
    Tool {
        tool: &'static str,
        status: ExitStatus,
        output: String,
    },
    #[error("the remote desktop owner {0} is not a regular macOS account")]
    Owner(Account),
    #[error("check the programs being installed")]
    Identity(#[from] IdentityError),
    #[error("read the remote desktop settings")]
    Load(#[from] LoadSettingsError),
    #[error("save the remote desktop settings")]
    Save(#[from] SaveSettingsError),
    #[error("record the installed programs")]
    Record(#[from] RecordError),
    #[error("find the signed-in accounts")]
    Console(#[from] ConsoleError),
    #[error("{target} did not unload in time")]
    StillLoaded { target: String },
    #[error("remote desktop is not installed on this Mac")]
    Missing,
    #[error("changing remote desktop needs an administrator")]
    NeedsAdministrator,
    #[error("{path} can be changed by someone who is not an administrator")]
    Unprotected { path: PathBuf },
    #[error("the files to install do not include Forge")]
    NoForge,
    #[error("{path} is not the file this version was released with")]
    Changed { path: PathBuf },
    #[error("the previous remote desktop could not be put back after: {cause}")]
    Restore {
        cause: Box<Self>,
        #[source]
        source: Box<Self>,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct MacService;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Guide {
    Always,
    WhenPermissionsAreMissing,
}

impl Guide {
    const fn mode(self) -> &'static str {
        match self {
            Self::Always => "setup",
            Self::WhenPermissionsAreMissing => "review",
        }
    }
}

fn failed(step: &'static str, path: &Path) -> impl FnOnce(io::Error) -> InstallError {
    let path = path.to_owned();
    move |source| InstallError::File { step, path, source }
}

fn run<I: AsRef<OsStr>>(
    tool: &'static str,
    arguments: impl IntoIterator<Item = I>,
) -> Result<(), InstallError> {
    let output = Command::new(tool)
        .args(arguments)
        .output()
        .map_err(|source| InstallError::Start { tool, source })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(InstallError::Tool {
            tool,
            status: output.status,
            output: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

fn remove(path: &Path) -> Result<(), InstallError> {
    let gone = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) => Err(error),
    };
    match gone {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed("remove", path)(error)),
        Ok(()) | Err(_) => Ok(()),
    }
}

fn write(path: &Path, content: &[u8]) -> Result<(), InstallError> {
    std::fs::write(path, content).map_err(failed("write", path))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
        .map_err(failed("set permissions on", path))
}

fn loaded(target: &str) -> Result<bool, InstallError> {
    Command::new(LAUNCHCTL)
        .args(["print", target])
        .output()
        .map(|output| output.status.success())
        .map_err(|source| InstallError::Start {
            tool: LAUNCHCTL,
            source,
        })
}

fn unload(target: &str) -> Result<(), InstallError> {
    if !loaded(target)? {
        return Ok(());
    }
    let asked = run(LAUNCHCTL, ["bootout", target]);
    for _ in 0..PATIENCE {
        if !loaded(target)? {
            return Ok(());
        }
        std::thread::sleep(PAUSE);
    }
    asked?;
    Err(InstallError::StillLoaded {
        target: target.to_owned(),
    })
}

fn agent_domains() -> Result<Vec<String>, InstallError> {
    let mut domains = Vec::new();
    for account in signed_in_accounts()? {
        let domain = format!("gui/{account}");
        if loaded(&domain)? {
            domains.push(domain);
        }
    }
    if loaded("login/0")? {
        domains.push("login/0".to_owned());
    }
    Ok(domains)
}

fn load() -> Result<(), InstallError> {
    let service = format!("system/{}", places::DAEMON);
    if !loaded(&service)? {
        run(
            LAUNCHCTL,
            [
                OsStr::new("bootstrap"),
                "system".as_ref(),
                places::daemon_plist().as_ref(),
            ],
        )?;
    }
    for domain in agent_domains()? {
        if !loaded(&format!("{domain}/{}", places::AGENT))? {
            run(
                LAUNCHCTL,
                [
                    OsStr::new("bootstrap"),
                    domain.as_ref(),
                    places::agent_plist().as_ref(),
                ],
            )?;
        }
    }
    Ok(())
}

fn unload_everything() -> Result<(), InstallError> {
    for domain in agent_domains()? {
        unload(&format!("{domain}/{}", places::AGENT))?;
    }
    unload(&format!("system/{}", places::DAEMON))
}

fn owner(account: &Account) -> Result<Account, InstallError> {
    match account.as_str().parse::<u32>() {
        Ok(number) if number >= 500 => Ok(Account::new(number.to_string())),
        Ok(_) | Err(_) => Err(InstallError::Owner(account.clone())),
    }
}

fn protected(folder: &Path) -> Result<PathBuf, InstallError> {
    let real = std::fs::canonicalize(folder).map_err(failed("find", folder))?;
    for path in [folder, real.as_path()]
        .into_iter()
        .flat_map(Path::ancestors)
    {
        if path.as_os_str().is_empty() {
            continue;
        }
        let metadata = std::fs::symlink_metadata(path).map_err(failed("inspect", path))?;
        let sticky_root = metadata.mode() & 0o1000 != 0 && path != real;
        let writable = metadata.mode() & 0o022 != 0 && !metadata.is_symlink() && !sticky_root;
        if metadata.uid() != 0 || writable {
            return Err(InstallError::Unprotected {
                path: path.to_owned(),
            });
        }
    }
    Ok(real)
}

fn files_under(folder: &Path, within: &Path) -> Result<Vec<PathBuf>, InstallError> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(folder.join(within)).map_err(failed("list", folder))?;
    for entry in entries {
        let entry = entry.map_err(failed("list", folder))?;
        let path = within.join(entry.file_name());
        let kind = entry.file_type().map_err(failed("inspect", folder))?;
        if kind.is_dir() {
            found.extend(files_under(folder, &path)?);
        } else {
            found.push(path);
        }
    }
    Ok(found)
}

fn unchanged(app: &Path, installation: &Installation) -> Result<(), InstallError> {
    let expected: BTreeMap<&Path, &Digest> = installation
        .digests
        .iter()
        .filter_map(|(path, digest)| Some((path.strip_prefix(places::APP_NAME).ok()?, digest)))
        .collect();
    let copied = files_under(app, Path::new(""))?;
    let same = copied.len() == expected.len();
    for path in &copied {
        let file = app.join(path);
        let found = File::open(&file)
            .and_then(|file| digest(&file))
            .map_err(failed("read", &file))?;
        if !same || expected.get(path.as_path()) != Some(&&found) {
            return Err(InstallError::Changed { path: file });
        }
    }
    if same {
        Ok(())
    } else {
        Err(InstallError::Changed {
            path: app.to_owned(),
        })
    }
}

fn checked(app: &Path) -> Result<Requirement, InstallError> {
    Requirement::of_our_app()?.check(app)?;
    for program in [places::SERVICE_PROGRAM, places::HELPER_PROGRAM] {
        let program = app.join(program);
        let (own, _) = Requirement::of(&program)?;
        own.check(&program)?;
    }
    let (identity, _) = Requirement::of(app)?;
    Ok(identity)
}

fn copied(source: &Path, next: &Path) -> Result<(), InstallError> {
    let folder = next
        .parent()
        .expect("invariant: the installed app has a folder");
    std::fs::create_dir_all(folder).map_err(failed("create", folder))?;
    remove(next)?;
    run("/usr/bin/ditto", [source, next])?;
    run(
        "/usr/sbin/chown",
        ["-RP".as_ref(), "root:wheel".as_ref(), next.as_os_str()],
    )?;
    run(
        "/bin/chmod",
        ["-RP".as_ref(), "u=rwX,go=rX".as_ref(), next.as_os_str()],
    )
}

struct Kept(Vec<(PathBuf, Option<Vec<u8>>)>);

impl Kept {
    fn of(paths: impl IntoIterator<Item = PathBuf>) -> Result<Self, InstallError> {
        paths
            .into_iter()
            .map(|path| match std::fs::read(&path) {
                Ok(content) => Ok((path, Some(content))),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((path, None)),
                Err(error) => Err(failed("read", &path)(error)),
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    fn put_back(&self) -> Result<(), InstallError> {
        for (path, content) in &self.0 {
            match content {
                Some(content) => write(path, content)?,
                None => remove(path)?,
            }
        }
        Ok(())
    }
}

fn settings_for(owner: Account) -> Result<Settings, InstallError> {
    let path = places::settings();
    if path.exists() {
        let kept = Settings::load(&path)?;
        if kept.owner == owner {
            return Ok(kept);
        }
    }
    Ok(Settings {
        owner,
        access: Access::Unattended,
    })
}

fn switch(
    next: &Path,
    settings: &Settings,
    programs: &Installed,
    version: &str,
) -> Result<(), InstallError> {
    let app = places::app();
    remove(&app)?;
    std::fs::rename(next, &app).map_err(failed("put in place", &app))?;
    settings.save(&places::settings())?;
    programs.save(&places::programs())?;
    write(&places::version(), version.as_bytes())?;
    write(&places::daemon_plist(), include_bytes!("daemon.plist"))?;
    write(&places::agent_plist(), include_bytes!("agent.plist"))?;
    load()?;
    wait_until_serving()
}

fn wait_until_serving() -> Result<(), InstallError> {
    let socket = places::service_socket();
    let mut attempts = 0;
    loop {
        match UnixStream::connect(&socket) {
            Ok(_) => return Ok(()),
            Err(error) if attempts == PATIENCE => return Err(failed("connect to", &socket)(error)),
            Err(_) => attempts += 1,
        }
        std::thread::sleep(PAUSE);
    }
}

fn restore(previous: &Path, kept: &Kept) -> Result<(), InstallError> {
    unload_everything()?;
    let app = places::app();
    if previous.exists() {
        remove(&app)?;
        std::fs::rename(previous, &app).map_err(failed("put back", &app))?;
        kept.put_back()?;
        load()
    } else if places::earlier_app().exists() {
        remove(&app)?;
        kept.put_back()?;
        load()
    } else {
        kept.put_back()?;
        remove(&app)?;
        remove(&places::state())?;
        remove(&places::runtime())
    }
}

fn place(installation: &Installation) -> Result<(), InstallError> {
    let owner = owner(&installation.owner)?;
    let files = protected(&installation.files)?;
    if !installation.digests.contains_key(Path::new("forge")) {
        return Err(InstallError::NoForge);
    }
    let programs = Installed::of(&installation.version, &installation.digests)?;
    let app = places::app();
    let next = app.with_file_name(".Remote Desktops for Artisan Editor.next.app");
    let previous = app.with_file_name(".Remote Desktops for Artisan Editor.previous.app");
    copied(&files.join(places::APP_NAME), &next)?;
    unchanged(&next, installation)?;
    let identity = checked(&next)?;
    let earlier = places::earlier_app();
    let installed = [&app, &earlier].into_iter().find(|app| app.exists());
    let first = installed.is_none();
    if let Some(installed) = installed
        && let Err(error) = identity.check(installed)
    {
        tracing::warn!(error = %diagnostics::chain(&error), "the new helper has another signer, so macOS asks for its permissions again");
    }
    let state = places::state();
    std::fs::create_dir_all(&state).map_err(failed("create", &state))?;
    let settings = settings_for(owner.clone())?;
    let kept = Kept::of([
        places::settings(),
        places::programs(),
        places::version(),
        places::daemon_plist(),
        places::agent_plist(),
    ])?;
    remove(&previous)?;
    if app.exists() {
        run("/usr/bin/ditto", [&app, &previous])?;
    }
    let switched = unload_everything()
        .and_then(|()| switch(&next, &settings, &programs, &installation.version));
    if let Err(cause) = switched {
        return Err(match restore(&previous, &kept) {
            Ok(()) => cause,
            Err(source) => InstallError::Restore {
                cause: Box::new(cause),
                source: Box::new(source),
            },
        });
    }
    remove(&previous)?;
    remove(&earlier)?;
    if let Err(error) = retire_artisan_screen(&owner) {
        tracing::warn!(%owner, error = %diagnostics::chain(&error), "remove the old Artisan Screen app");
    }
    let guide = if first {
        Guide::Always
    } else {
        Guide::WhenPermissionsAreMissing
    };
    if let Err(error) = open_setup(&owner, guide) {
        tracing::warn!(%owner, error = %diagnostics::chain(&error), "open the permission setup");
    }
    Ok(())
}

fn as_owner(owner: &Account, arguments: &[&OsStr]) -> Result<(), InstallError> {
    let user = format!("#{owner}");
    let prefix = [
        OsStr::new("asuser"),
        owner.as_str().as_ref(),
        "/usr/bin/sudo".as_ref(),
        "-H".as_ref(),
        "-u".as_ref(),
        user.as_ref(),
    ];
    run(LAUNCHCTL, prefix.iter().chain(arguments))
}

fn forget_logs(account: &Account) -> Result<(), InstallError> {
    as_owner(
        account,
        &[
            "/bin/sh".as_ref(),
            "-c".as_ref(),
            r#"/bin/rm -rf "$HOME/Library/Logs/Artisan Remote Desktop""#.as_ref(),
        ],
    )
}

fn retire_artisan_screen(owner: &Account) -> Result<(), InstallError> {
    as_owner(
        owner,
        &[
            "/bin/sh".as_ref(),
            "-c".as_ref(),
            r#"/bin/rm -rf "$HOME/Applications/Artisan Screen.app""#.as_ref(),
        ],
    )
}

fn open_setup(owner: &Account, guide: Guide) -> Result<(), InstallError> {
    if !signed_in_accounts()?.contains(owner) {
        return Ok(());
    }
    as_owner(
        owner,
        &[
            "/usr/bin/open".as_ref(),
            "-n".as_ref(),
            places::app().as_os_str(),
            "--args".as_ref(),
            guide.mode().as_ref(),
        ],
    )
}

fn take_away() -> Result<(), InstallError> {
    unload_everything()?;
    for account in signed_in_accounts()? {
        if let Err(error) = forget_logs(&account) {
            tracing::warn!(%account, error = %diagnostics::chain(&error), "remove the desktop helper logs");
        }
    }
    for path in [
        places::daemon_plist(),
        places::agent_plist(),
        places::app(),
        places::earlier_app(),
        places::state(),
        places::runtime(),
        logs::shared_folder(),
    ] {
        remove(&path)?;
    }
    Ok(())
}

fn elevated() -> Result<(), InstallError> {
    if unsafe { libc::geteuid() } == 0 {
        Ok(())
    } else {
        Err(InstallError::NeedsAdministrator)
    }
}

fn installed() -> Result<(), InstallError> {
    elevated()?;
    if places::app().is_dir() || places::earlier_app().is_dir() {
        Ok(())
    } else {
        Err(InstallError::Missing)
    }
}

impl Service for MacService {
    type Error = InstallError;

    fn program(&self) -> PathBuf {
        places::app().join(places::SERVICE_PROGRAM)
    }

    fn status(&self) -> Result<ServiceStatus, InstallError> {
        let path = places::version();
        let version = match std::fs::read_to_string(&path) {
            Ok(version) => version.trim().to_owned(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(ServiceStatus::Missing);
            }
            Err(error) => return Err(failed("read", &path)(error)),
        };
        let socket = places::service_socket();
        match UnixStream::connect(&socket) {
            Ok(_) => Ok(ServiceStatus::Running { version }),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(ServiceStatus::Stopped { version })
            }
            Err(error) => Err(failed("connect to", &socket)(error)),
        }
    }

    fn install(&self, installation: &Installation) -> Result<(), InstallError> {
        elevated()?;
        place(installation)
    }

    fn start(&self) -> Result<(), InstallError> {
        installed()?;
        load()
    }

    fn stop(&self) -> Result<(), InstallError> {
        installed()?;
        unload_everything()
    }

    fn remove(&self) -> Result<(), InstallError> {
        elevated()?;
        take_away()
    }
}
