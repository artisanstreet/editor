use super::{
    COMPUTER_PROGRAM, FORGE_PROGRAM, HELPER_PROGRAM, INSTALLED, PROGRAMS, SERVICE_PROGRAM,
    SETTINGS,
    trust::{self, TrustError},
};
use crate::{
    broker::{
        LoadSettingsError, SaveSettingsError, Settings,
        admission::{Installed, RecordError},
    },
    ipc::{Access, Account},
    platform::{Installation, ServiceStatus},
};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs::File,
    io::{ErrorKind, Write as _},
    os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
};

const UNIT: &str = "artisan-desktop.service";
const UNIT_FILE: &str = "/etc/systemd/system/artisan-desktop.service";
const UNIT_TEXT: &str = include_str!("artisan-desktop.service");
const STAGED: &str = "/usr/local/libexec/artisan-desktop.next";
const STATE: &str = "/var/lib/artisan-desktop";
const VERSION: &str = "version";
const SYSTEMD: &str = "/run/systemd/system";
const DECLARATIVE: &str = "/etc/NIXOS";
const LABELS: &str = "/sys/fs/selinux/enforce";
const SEARCH: &str = "/run/current-system/sw/bin:/usr/sbin:/usr/bin:/sbin:/bin";

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("Remote desktop needs systemd, which does not manage this computer.")]
    NoSystemd,
    #[error(
        "This computer's services are declared in its NixOS configuration. Change remote desktop there instead."
    )]
    Declared,
    #[error("This computer keeps {path} read-only, so remote desktop cannot be installed.")]
    ReadOnly { path: PathBuf },
    #[error("an administrator has to install remote desktop, not user {user}")]
    NotElevated { user: u32 },
    #[error("check the remote desktop programs")]
    Trust(#[from] TrustError),
    #[error("record the installed programs")]
    Record(#[from] RecordError),
    #[error("{step} at {path}")]
    File {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the remote desktop settings")]
    LoadSettings(#[from] LoadSettingsError),
    #[error("write the remote desktop settings")]
    SaveSettings(#[from] SaveSettingsError),
    #[error("run {program}")]
    Run {
        program: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("{program} {action} ended with {status}: {message}")]
    Refused {
        program: &'static str,
        action: String,
        status: ExitStatus,
        message: String,
    },
    #[error("the new version did not start, so the earlier one was put back")]
    UpdateFailed(#[source] Box<Self>),
}

fn file_failed(step: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> ServiceError {
    let path = path.to_owned();
    move |source| {
        if source.kind() == ErrorKind::ReadOnlyFilesystem {
            ServiceError::ReadOnly { path }
        } else {
            ServiceError::File { step, path, source }
        }
    }
}

fn run(program: &'static str, arguments: &[&str]) -> Result<String, ServiceError> {
    let output = Command::new(program)
        .args(arguments)
        .env("PATH", SEARCH)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|source| ServiceError::Run { program, source })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(ServiceError::Refused {
            program,
            action: arguments.join(" "),
            status: output.status,
            message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

fn exists(path: &Path) -> Result<bool, ServiceError> {
    path.try_exists().map_err(file_failed("look", path))
}

fn manageable() -> Result<(), ServiceError> {
    if !exists(Path::new(SYSTEMD))? {
        return Err(ServiceError::NoSystemd);
    }
    Ok(())
}

fn elevated() -> Result<(), ServiceError> {
    let user = rustix::process::geteuid().as_raw();
    if user == 0 {
        Ok(())
    } else {
        Err(ServiceError::NotElevated { user })
    }
}

fn undeclared() -> Result<(), ServiceError> {
    if exists(Path::new(DECLARATIVE))? {
        Err(ServiceError::Declared)
    } else {
        Ok(())
    }
}

fn delete_folder(path: &Path) -> Result<(), ServiceError> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(file_failed("remove the folder", path)(error))
        }
        Ok(()) | Err(_) => Ok(()),
    }
}

fn copy(from: &Path, to: &Path) -> Result<(), ServiceError> {
    let folder = to
        .parent()
        .expect("invariant: a delivered file is inside a folder");
    std::fs::create_dir_all(folder).map_err(file_failed("create the folder", folder))?;
    let mut source = trust::open(from)?;
    let mut target = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(to)
        .map_err(file_failed("create the program", to))?;
    std::io::copy(&mut source, &mut target)
        .and_then(|_| target.set_permissions(std::fs::Permissions::from_mode(0o755)))
        .and_then(|()| target.sync_all())
        .map_err(file_failed("copy the program", to))
}

fn stage(installation: &Installation) -> Result<(), ServiceError> {
    let digests = &installation.digests;
    for name in [
        SERVICE_PROGRAM,
        HELPER_PROGRAM,
        COMPUTER_PROGRAM,
        FORGE_PROGRAM,
    ] {
        if !digests.contains_key(Path::new(name)) {
            return Err(TrustError::Missing { name: name.into() }.into());
        }
    }
    let files = trust::protected(&installation.files)?;
    trust::expected(&files, digests)?;
    let staged = Path::new(STAGED);
    delete_folder(staged)?;
    std::fs::create_dir_all(staged).map_err(file_failed("create the folder", staged))?;
    std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755))
        .map_err(file_failed("protect the folder", staged))?;
    for name in digests.keys() {
        copy(&trust::protected(&files.join(name))?, &staged.join(name))?;
    }
    trust::verify(&trust::protected(staged)?, digests)?;
    Installed::of(&installation.version, digests)?.save(&staged.join(INSTALLED))?;
    let version = staged.join(VERSION);
    std::fs::write(&version, &installation.version)
        .map_err(file_failed("record the version", &version))
}

fn exchange() -> Result<bool, ServiceError> {
    let (staged, programs) = (Path::new(STAGED), Path::new(PROGRAMS));
    let update = exists(programs)?;
    let flags = if update {
        RenameFlags::EXCHANGE
    } else {
        RenameFlags::NOREPLACE
    };
    renameat_with(CWD, staged, CWD, programs, flags)
        .map_err(|error| file_failed("put the programs in place", programs)(error.into()))?;
    Ok(update)
}

fn replace(path: &Path, bytes: &[u8]) -> Result<(), ServiceError> {
    let next = path.with_extension("next");
    let write = || {
        let mut file = File::create(&next)?;
        file.write_all(bytes)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        file.sync_all()?;
        std::fs::rename(&next, path)
    };
    write().map_err(file_failed("write the service description", path))
}

fn label() -> Result<(), ServiceError> {
    if exists(Path::new(LABELS))? {
        run("restorecon", &["-RF", PROGRAMS, UNIT_FILE, STATE])?;
    }
    Ok(())
}

pub(super) fn settled(kept: Option<Settings>, owner: &Account) -> Settings {
    kept.filter(|kept| kept.owner == *owner)
        .unwrap_or_else(|| Settings {
            owner: owner.clone(),
            access: Access::AskSomeone,
        })
}

fn write_settings(owner: &Account) -> Result<(), ServiceError> {
    let (state, path) = (Path::new(STATE), Path::new(SETTINGS));
    std::fs::create_dir_all(state).map_err(file_failed("create the folder", state))?;
    let kept = if exists(path)? {
        Some(Settings::load(path)?)
    } else {
        None
    };
    settled(kept, owner).save(path)?;
    Ok(())
}

fn active() -> Result<bool, ServiceError> {
    match run("systemctl", &["is-active", UNIT]) {
        Ok(_) => Ok(true),
        Err(ServiceError::Refused { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

fn settle(running: bool) -> Result<(), ServiceError> {
    label()?;
    run("systemctl", &["daemon-reload"])?;
    run("systemctl", &["enable", UNIT])?;
    if running {
        run("systemctl", &["restart", UNIT])?;
    }
    Ok(())
}

fn put_back(unit: &[u8], running: bool) -> Result<(), ServiceError> {
    exchange()?;
    replace(Path::new(UNIT_FILE), unit)?;
    settle(running)
}

fn earlier_unit() -> Result<Option<Vec<u8>>, ServiceError> {
    let path = Path::new(UNIT_FILE);
    match std::fs::read(path) {
        Ok(unit) => Ok(Some(unit)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(file_failed("read the service description", path)(error)),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Service;

impl crate::platform::Service for Service {
    type Error = ServiceError;

    fn program(&self) -> PathBuf {
        Path::new(PROGRAMS).join(SERVICE_PROGRAM)
    }

    fn status(&self) -> Result<ServiceStatus, ServiceError> {
        let path = Path::new(PROGRAMS).join(VERSION);
        let version = match std::fs::read_to_string(&path) {
            Ok(version) => version,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(ServiceStatus::Missing),
            Err(error) => return Err(file_failed("read the version", &path)(error)),
        };
        if !exists(Path::new(UNIT_FILE))? {
            return Ok(ServiceStatus::Missing);
        }
        manageable()?;
        Ok(if active()? {
            ServiceStatus::Running { version }
        } else {
            ServiceStatus::Stopped { version }
        })
    }

    fn install(&self, installation: &Installation) -> Result<(), ServiceError> {
        manageable()?;
        elevated()?;
        undeclared()?;
        stage(installation)?;
        write_settings(&installation.owner)?;
        let earlier = earlier_unit()?;
        let running = active()?;
        let update = exchange()?;
        let finished =
            replace(Path::new(UNIT_FILE), UNIT_TEXT.as_bytes()).and_then(|()| settle(running));
        if let Err(error) = finished {
            let Some(unit) = earlier.filter(|_| update) else {
                return Err(error);
            };
            tracing::error!(error = %diagnostics::chain(&error), "put the earlier remote desktop service back");
            put_back(&unit, running)?;
            return Err(ServiceError::UpdateFailed(Box::new(error)));
        }
        delete_folder(Path::new(STAGED))
    }

    fn start(&self) -> Result<(), ServiceError> {
        manageable()?;
        run("systemctl", &["start", UNIT]).map(|_| ())
    }

    fn stop(&self) -> Result<(), ServiceError> {
        manageable()?;
        run("systemctl", &["stop", UNIT]).map(|_| ())
    }

    fn remove(&self) -> Result<(), ServiceError> {
        manageable()?;
        elevated()?;
        undeclared()?;
        let unit = Path::new(UNIT_FILE);
        if exists(unit)? {
            run("systemctl", &["disable", "--now", UNIT])?;
            std::fs::remove_file(unit).map_err(file_failed("remove the service", unit))?;
            run("systemctl", &["daemon-reload"])?;
        }
        for folder in [PROGRAMS, STAGED, STATE] {
            delete_folder(Path::new(folder))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../tests/platform/linux/service.rs"]
mod tests;
