use super::{
    DIRECTORY_VARIABLE, RUNTIME, SETTINGS,
    device::server::{self, Offer, ServeError},
    environment::{self, Surroundings, Variables},
    helper_program,
    login::{self, CONSOLE, Entry, Graphics, LoginError},
};
use crate::{
    broker::{LoadSettingsError, Settings},
    ipc::{Access, DeviceAccess, Endpoint, HelperRole, ScreenSession, SessionScene},
    platform::{Launched, Peer},
};
use std::{
    collections::BTreeMap,
    os::unix::{
        fs::{DirBuilderExt as _, lchown},
        process::CommandExt as _,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

const OWN: &str = "own";

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("read which account shows session {session}")]
    Session {
        session: crate::ipc::SessionId,
        #[source]
        source: LoginError,
    },
    #[error("read the owner of remote desktop")]
    Settings(#[from] LoadSettingsError),
    #[error("account {account} is not a user number")]
    Account { account: crate::ipc::Account },
    #[error("list the programs of session {session}")]
    Programs {
        session: crate::ipc::SessionId,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "agents only work on an unlocked desktop of a signed-in person, not in session {session}"
    )]
    NoDesktopForAgents { session: crate::ipc::SessionId },
    #[error("prepare the helper directory {path}")]
    Directory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("start {program} for user {user}")]
    Start {
        program: PathBuf,
        user: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("serve devices to helper {process}")]
    Devices {
        process: u32,
        #[source]
        source: ServeError,
    },
    #[error("end helper {process}")]
    Stop {
        process: u32,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    Itself,
    ItselfWatched,
    Service,
}

pub(super) const fn allowed(role: HelperRole, scene: &SessionScene, user: u32) -> bool {
    match (role, scene) {
        (HelperRole::Screen, _) => true,
        (HelperRole::Agent, SessionScene::Active { .. }) => user != 0,
        (HelperRole::Agent, SessionScene::SignIn | SessionScene::Locked { .. }) => false,
    }
}

pub(super) fn reach(
    role: HelperRole,
    scene: &SessionScene,
    variables: &Variables,
    access: Access,
) -> Reach {
    if role == HelperRole::Agent {
        return Reach::Itself;
    }
    let shows = |name| variables.contains_key(name);
    match scene {
        SessionScene::SignIn => Reach::Service,
        SessionScene::Active { .. } | SessionScene::Locked { .. } => {
            if !shows("WAYLAND_DISPLAY") {
                return if shows("DISPLAY") {
                    Reach::Itself
                } else {
                    Reach::Service
                };
            }
            let desktop = |known: &[&str]| {
                variables.get("XDG_CURRENT_DESKTOP").is_some_and(|names| {
                    names
                        .split(':')
                        .any(|name| known.iter().any(|known| name.eq_ignore_ascii_case(known)))
                })
            };
            let wlroots = shows("HYPRLAND_INSTANCE_SIGNATURE")
                || shows("SWAYSOCK")
                || desktop(&["sway", "river", "labwc", "wayfire", "dwl", "wlroots"]);
            let portal_works = matches!(scene, SessionScene::Active { .. }) || desktop(&["kde"]);
            match (wlroots, access) {
                (true, _) => Reach::ItselfWatched,
                (false, Access::AskSomeone) if portal_works => Reach::ItselfWatched,
                (false, Access::AskSomeone | Access::Unattended) => Reach::Service,
            }
        }
    }
}

#[derive(Debug)]
struct Helper {
    child: Child,
    directory: PathBuf,
    user: u32,
    variables: Variables,
}

#[derive(Debug)]
pub struct Launcher {
    program: PathBuf,
    next: u64,
    helpers: BTreeMap<u32, Helper>,
}

fn owner() -> Result<u32, LaunchError> {
    let account = Settings::load(Path::new(SETTINGS))?.owner;
    account
        .as_str()
        .parse()
        .map_err(|source: std::num::ParseIntError| {
            tracing::warn!(%account, error = %source, "read the owner of remote desktop");
            LaunchError::Account { account }
        })
}

fn surroundings(session: &ScreenSession) -> Result<(u32, Surroundings), LaunchError> {
    let entry = if session.id.as_str() == CONSOLE {
        Entry {
            user: owner()?,
            graphics: Graphics::Unstated,
        }
    } else {
        login::look_up(&session.id).map_err(|source| LaunchError::Session {
            session: session.id.clone(),
            source,
        })?
    };
    let processes = environment::processes().map_err(|source| LaunchError::Programs {
        session: session.id.clone(),
        source,
    })?;
    let mut around = environment::surroundings(processes, entry.user, &session.id, entry.graphics);
    if session.id.as_str() == CONSOLE {
        around.variables.clear();
    } else if entry.graphics == Graphics::Wayland
        && !around.variables.contains_key("WAYLAND_DISPLAY")
        && let Some(socket) = environment::wayland_socket(entry.user)
    {
        around
            .variables
            .insert("WAYLAND_DISPLAY".to_owned(), socket);
    }
    around
        .variables
        .entry("XDG_RUNTIME_DIR".to_owned())
        .or_insert_with(|| format!("/run/user/{}", entry.user));
    Ok((entry.user, around))
}

impl Launcher {
    pub(super) fn open() -> Self {
        Self {
            program: helper_program(),
            next: 0,
            helpers: BTreeMap::new(),
        }
    }

    fn directory(&mut self, user: u32) -> Result<PathBuf, LaunchError> {
        let path = Path::new(RUNTIME).join(format!("helper-{}", self.next));
        self.next = self
            .next
            .checked_add(1)
            .expect("invariant: desktop helpers fit in u64");
        let prepare = || {
            if path.exists() {
                std::fs::remove_dir_all(&path)?;
            }
            let own = path.join(OWN);
            std::fs::DirBuilder::new().mode(0o755).create(&path)?;
            std::fs::DirBuilder::new().mode(0o711).create(&own)?;
            lchown(&own, Some(user), None)
        };
        prepare().map_err(|source| LaunchError::Directory {
            path: path.clone(),
            source,
        })?;
        Ok(path)
    }
}

impl crate::platform::Launcher for Launcher {
    type Error = LaunchError;

    fn launch(
        &mut self,
        role: HelperRole,
        session: &ScreenSession,
    ) -> Result<Launched, LaunchError> {
        let (user, around) = surroundings(session)?;
        if !allowed(role, &session.scene, user) {
            return Err(LaunchError::NoDesktopForAgents {
                session: session.id.clone(),
            });
        }
        let directory = self.directory(user)?;
        let child = Command::new(&self.program)
            .env_clear()
            .envs(&around.variables)
            .env(
                "PATH",
                "/run/current-system/sw/bin:/usr/local/bin:/usr/bin:/bin",
            )
            .env(DIRECTORY_VARIABLE, directory.join(OWN))
            .current_dir("/")
            .stdin(Stdio::null())
            .gid(around.group.unwrap_or(user))
            .uid(user)
            .spawn()
            .map_err(|source| LaunchError::Start {
                program: self.program.clone(),
                user,
                source,
            })?;
        let process = child.id();
        tracing::info!(process, user, ?role, session = %session.id, "start a desktop helper");
        self.helpers.insert(
            process,
            Helper {
                child,
                directory,
                user,
                variables: around.variables,
            },
        );
        Ok(Launched::Process(process))
    }

    fn devices(
        &mut self,
        role: HelperRole,
        session: &ScreenSession,
        helper: &Peer,
    ) -> Result<DeviceAccess, LaunchError> {
        let known = self
            .helpers
            .get(&helper.process)
            .expect("invariant: the broker only asks about helpers it launched");
        let access = Settings::load(Path::new(SETTINGS))?.access;
        let reach = reach(role, &session.scene, &known.variables, access);
        tracing::info!(process = helper.process, ?role, ?reach, session = %session.id, "choose how a helper reaches the screen");
        let serve = |offer| {
            let socket = known.directory.join("devices.sock");
            server::serve(
                &socket,
                known.user,
                helper.process,
                session.id.clone(),
                offer,
            )
            .map_err(|source| LaunchError::Devices {
                process: helper.process,
                source,
            })?;
            Ok(Endpoint::Socket(socket))
        };
        match reach {
            Reach::Itself => Ok(DeviceAccess::Own),
            Reach::ItselfWatched => serve(Offer::Touches).map(DeviceAccess::Touches),
            Reach::Service => serve(Offer::Everything).map(DeviceAccess::Channel),
        }
    }

    fn stop(&mut self, helper: &Launched) -> Result<(), LaunchError> {
        let Launched::Process(process) = helper else {
            unreachable!("invariant: Linux helpers are followed by process, not {helper:?}");
        };
        let Some(mut known) = self.helpers.remove(process) else {
            return Ok(());
        };
        let failed = |source| LaunchError::Stop {
            process: *process,
            source,
        };
        if known.child.try_wait().map_err(failed)?.is_none() {
            known.child.kill().map_err(failed)?;
        }
        let status = known.child.wait().map_err(failed)?;
        tracing::info!(process, %status, "a desktop helper ended");
        std::fs::remove_dir_all(&known.directory).map_err(|source| LaunchError::Directory {
            path: known.directory.clone(),
            source,
        })
    }
}

#[cfg(test)]
#[path = "../../../tests/platform/linux/launcher.rs"]
mod tests;
