use crate::core::{EditorFiles, HostId, SettingsPage};
use crate::qualification::fixture::{
    Fixture, ForgeServer, InvalidFixture, PairingError, SeedError, StartForgeError,
};
use crate::qualification::sign_in::{ForgeInvite, JoinForgeError, MACHINE_ID, join_forge};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FORGE_PORTS: Range<u16> = 20_000..30_000;

#[derive(Debug, thiserror::Error)]
pub enum RouteError {
    #[error("unknown route: {route}")]
    Route { route: String },
    #[error("unknown settings page: {page}")]
    SettingsPage { page: String },
}

#[derive(Debug, thiserror::Error)]
pub enum ScenarioError {
    #[error("create a capture directory")]
    Directory(#[source] std::io::Error),
    #[error("read the Editor directory {}", path.display())]
    ListEditor {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("capture requires an empty Editor directory, but {} holds files", path.display())]
    EditorNotEmpty { path: PathBuf },
    #[error("read the capture fixture {}", path.display())]
    ReadFixture {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("decode the capture fixture {}", path.display())]
    DecodeFixture {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("check the capture fixture")]
    InvalidFixture(#[source] InvalidFixture),
    #[error("create {}", path.display())]
    CreateDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("find two free ports for the capture Forge and its browser listener in {ports:?}")]
    NoForgePorts { ports: Range<u16> },
    #[error("start the capture Forge")]
    Start(#[source] StartForgeError),
    #[error("seed the capture Forge")]
    Seed(#[source] SeedError),
    #[error("invite the capture Editor to Forge")]
    Invite(#[source] PairingError),
    #[error("start the latency proxy")]
    Proxy(#[source] std::io::Error),
    #[error("sign the capture Editor in to its Forge")]
    Join(#[source] JoinForgeError),
    #[error("open the capture Editor's core")]
    Core(#[source] crate::qualification::sign_in::OpenSignedInError),
}

#[derive(Debug, thiserror::Error)]
#[error("the capture fixture has no thread to show")]
pub struct NoThread;

#[derive(Debug, thiserror::Error)]
#[error("the capture fixture has no running machine {id}")]
pub struct UnknownMachine {
    id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Thread(Option<String>),
    NewThread(Option<String>),
    Settings(SettingsPage),
    Marketplace,
    Computers,
    Usage,
    Local(LocalScreen),
    Dictation,
    Setup(crate::shell::entry::setup::Page),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalScreen {
    Welcome,
    Account,
    Marketplace,
    Workspace,
}

#[cfg(windows)]
impl Route {
    pub(crate) fn parse(text: &str) -> Result<Self, RouteError> {
        use crate::shell::entry::setup::Page;
        let (head, tail) = text
            .split_once(':')
            .map_or((text, None), |(head, tail)| (head, Some(tail)));
        match (head, tail) {
            ("local", Some("welcome")) => Ok(Self::Local(LocalScreen::Welcome)),
            ("local", Some("account")) => Ok(Self::Local(LocalScreen::Account)),
            ("local", Some("marketplace")) => Ok(Self::Local(LocalScreen::Marketplace)),
            ("local", Some("workspace")) => Ok(Self::Local(LocalScreen::Workspace)),
            ("setup", Some("dictation")) => Ok(Self::Dictation),
            ("setup", Some("welcome")) => Ok(Self::Setup(Page::Welcome)),
            ("setup", Some("choice")) => Ok(Self::Setup(Page::Choice)),
            ("setup", Some("sign-in")) => Ok(Self::Setup(Page::SignIn)),
            ("setup", Some("connecting")) => Ok(Self::Setup(Page::Connecting)),
            ("setup", Some("engines")) => Ok(Self::Setup(Page::Engines)),
            ("setup", Some("accounts")) => Ok(Self::Setup(Page::Accounts)),
            ("setup", Some("features")) => Ok(Self::Setup(Page::Features)),
            ("setup", Some("speech")) => Ok(Self::Setup(Page::Speech)),
            ("setup", Some("desktop")) => Ok(Self::Setup(Page::Desktop)),
            ("setup", Some("defaults")) => Ok(Self::Setup(Page::Defaults)),
            ("thread", thread) => Ok(Self::Thread(thread.map(str::to_owned))),
            ("new-thread", project) => Ok(Self::NewThread(project.map(str::to_owned))),
            ("marketplace", None) => Ok(Self::Marketplace),
            ("computers", None) => Ok(Self::Computers),
            ("usage", None) => Ok(Self::Usage),
            ("settings", Some(page)) => Ok(Self::Settings(settings_page(page)?)),
            _ => Err(RouteError::Route {
                route: text.to_owned(),
            }),
        }
    }
}

#[cfg(windows)]
fn settings_page(name: &str) -> Result<SettingsPage, RouteError> {
    Ok(match name {
        "general" => SettingsPage::General,
        "experiments" => SettingsPage::Experiments,
        "daemon" => SettingsPage::Daemon,
        "daemon-models" => SettingsPage::DaemonModels,
        "daemon-activity" => SettingsPage::DaemonActivity,
        "threads" => SettingsPage::Threads,
        "hosts" => SettingsPage::Hosts,
        "about" => SettingsPage::About,
        "prompt" => SettingsPage::GlobalPrompt,
        "memory" => SettingsPage::Memory,
        "extensions" => SettingsPage::Extensions,
        "browser" => SettingsPage::Section(crate::core::SettingsSection::Browser),
        "remote-desktops" => SettingsPage::RemoteDesktops,
        "speech" => SettingsPage::Speech,
        "account" => SettingsPage::Account,
        "claude" => SettingsPage::Engine(artisan_api::EngineId::Claude),
        "codex" => SettingsPage::Engine(artisan_api::EngineId::Codex),
        "opencode" => SettingsPage::Engine(artisan_api::EngineId::OpenCode),
        _ => {
            return Err(RouteError::SettingsPage {
                page: name.to_owned(),
            });
        }
    })
}

fn available_pairs() -> impl Iterator<Item = SocketAddr> {
    FORGE_PORTS
        .step_by(2)
        .filter(|port| {
            TcpListener::bind((Ipv4Addr::LOCALHOST, *port)).is_ok()
                && TcpListener::bind((Ipv4Addr::LOCALHOST, port + 1)).is_ok()
        })
        .map(|port| SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
}

async fn capture_forge(
    dir: PathBuf,
    candidates: impl Iterator<Item = SocketAddr>,
) -> Result<ForgeServer, ScenarioError> {
    for address in candidates {
        match ForgeServer::start(dir.clone(), address).await {
            Ok(server) => return Ok(server),
            Err(StartForgeError::Start { source, .. })
                if matches!(source.as_ref(), forge_http::StartError::Bind(error)
                    if error.source.kind() == std::io::ErrorKind::AddrInUse) =>
            {
                tracing::debug!(%address, %source, "capture port was taken during startup");
            }
            Err(error) => return Err(ScenarioError::Start(error)),
        }
    }
    Err(ScenarioError::NoForgePorts { ports: FORGE_PORTS })
}

pub(crate) struct Served {
    forge: Option<ForgeServer>,
    machines: BTreeMap<String, ForgeServer>,
}

impl Served {
    pub(crate) fn serve(
        fixture_path: &Path,
        root: &Path,
        editor_dir: &Path,
    ) -> Result<Self, ScenarioError> {
        if editor_dir.exists()
            && std::fs::read_dir(editor_dir)
                .map_err(|source| ScenarioError::ListEditor {
                    path: editor_dir.to_owned(),
                    source,
                })?
                .next()
                .is_some()
        {
            return Err(ScenarioError::EditorNotEmpty {
                path: editor_dir.to_owned(),
            });
        }
        Self::launch(
            fixture_path,
            root,
            editor_dir,
            None,
            HostId(MACHINE_ID.to_owned()),
        )
        .map(|launched| launched.0)
    }

    fn launch(
        fixture_path: &Path,
        root: &Path,
        editor_dir: &Path,
        latency: Option<Duration>,
        primary: HostId,
    ) -> Result<(Self, EditorFiles, HostId, Fixture), ScenarioError> {
        let bytes = std::fs::read(fixture_path).map_err(|source| ScenarioError::ReadFixture {
            path: fixture_path.to_owned(),
            source,
        })?;
        let fixture: Fixture =
            serde_json::from_slice(&bytes).map_err(|source| ScenarioError::DecodeFixture {
                path: fixture_path.to_owned(),
                source,
            })?;
        fixture.validate().map_err(ScenarioError::InvalidFixture)?;
        let forge_dir = root.join("forge");
        for path in [&forge_dir, editor_dir] {
            std::fs::create_dir_all(path).map_err(|source| ScenarioError::CreateDirectory {
                path: path.to_owned(),
                source,
            })?;
        }
        let runtime = crate::core::runtime::runtime();
        let server = runtime.block_on(capture_forge(forge_dir, available_pairs()))?;
        runtime
            .block_on(fixture.seed(&server.store))
            .map_err(ScenarioError::Seed)?;
        let mut pairing = runtime
            .block_on(server.pairing_input())
            .map_err(ScenarioError::Invite)?;
        if let Some(delay) = latency {
            pairing.address = runtime
                .block_on(super::latency::proxy(server.address, delay))
                .map_err(ScenarioError::Proxy)?
                .to_string();
        }
        let mut invites = vec![ForgeInvite {
            host: primary,
            name: fixture
                .stage
                .machine
                .clone()
                .unwrap_or_else(|| "Forge".to_owned()),
            pairing,
        }];
        let mut machines = BTreeMap::new();
        for machine in &fixture.stage.machines {
            let machine_dir = root.join(format!("forge-{}", machine.id));
            std::fs::create_dir_all(&machine_dir).map_err(|source| {
                ScenarioError::CreateDirectory {
                    path: machine_dir.clone(),
                    source,
                }
            })?;
            let server = runtime.block_on(capture_forge(machine_dir, available_pairs()))?;
            runtime
                .block_on(machine.fixture().seed(&server.store))
                .map_err(ScenarioError::Seed)?;
            invites.push(ForgeInvite {
                host: machine.host(),
                name: machine.name.clone(),
                pairing: runtime
                    .block_on(server.pairing_input())
                    .map_err(ScenarioError::Invite)?,
            });
            machines.insert(machine.id.clone(), server);
        }
        let files = EditorFiles {
            dir: editor_dir.to_path_buf(),
        };
        let account = fixture.stage.account.as_deref().unwrap_or("Capture");
        let host = join_forge(&files, account, &invites).map_err(ScenarioError::Join)?;
        Ok((
            Self {
                forge: Some(server),
                machines,
            },
            files,
            host,
            fixture,
        ))
    }

    pub(crate) fn shutdown(&mut self) {
        let machines = std::mem::take(&mut self.machines).into_values();
        for server in self.forge.take().into_iter().chain(machines) {
            stop(server);
        }
    }
}

fn stop(server: ForgeServer) {
    if let Err(error) = crate::core::runtime::runtime().block_on(server.shutdown()) {
        tracing::warn!(
            error = %::diagnostics::chain(&error),
            "could not stop the capture Forge"
        );
    }
}

#[cfg(windows)]
pub(crate) struct Scenario {
    pub(crate) host: HostId,
    pub(super) fixture: Fixture,
    served: Served,
    _directory: tempfile::TempDir,
}

#[cfg(windows)]
impl Scenario {
    pub(crate) fn start(
        fixture_path: &Path,
        latency: Option<Duration>,
        route: &Route,
    ) -> Result<(Self, crate::core::Core), ScenarioError> {
        let directory = tempfile::tempdir().map_err(ScenarioError::Directory)?;
        let editor_dir = directory.path().join("editor");
        let primary = if matches!(route, Route::Local(_)) {
            HostId::local()
        } else {
            HostId(MACHINE_ID.to_owned())
        };
        let (served, files, host, fixture) = Served::launch(
            fixture_path,
            directory.path(),
            &editor_dir,
            latency,
            primary,
        )?;
        let core = if let Route::Local(screen) = route {
            crate::qualification::sign_in::open_local(files, *screen != LocalScreen::Welcome)
                .map_err(ScenarioError::Core)?
        } else {
            let mut core = crate::qualification::sign_in::open_signed_in(files)
                .map_err(ScenarioError::Core)?;
            if *route == Route::Dictation {
                core.set_setting("voice_enabled", true.into())
                    .expect("invariant: the fixture can enable voice");
            }
            core
        };
        Ok((
            Self {
                host,
                fixture,
                served,
                _directory: directory,
            },
            core,
        ))
    }

    pub(crate) fn screen(&self, route: &Route) -> Result<crate::core::Screen, NoThread> {
        Ok(match route {
            Route::Local(LocalScreen::Account) => {
                crate::core::Screen::Settings(SettingsPage::Account)
            }
            Route::Local(LocalScreen::Marketplace) | Route::Marketplace => {
                crate::core::Screen::Marketplace
            }
            Route::Local(LocalScreen::Welcome) => crate::core::Screen::Home,
            Route::Local(LocalScreen::Workspace) | Route::Dictation | Route::Setup(_) => {
                crate::core::Screen::NewThread {
                    host: self.host.clone(),
                    project: None,
                }
            }
            Route::Thread(thread) => {
                let thread = match thread {
                    Some(thread) => thread.clone(),
                    None => self
                        .fixture
                        .threads
                        .first()
                        .ok_or(NoThread)?
                        .id
                        .as_str()
                        .to_owned(),
                };
                crate::core::Screen::Thread {
                    host: self.host.clone(),
                    thread: artisan_api::ThreadId::from(thread),
                }
            }
            Route::NewThread(project) => crate::core::Screen::NewThread {
                host: self.host.clone(),
                project: project.clone().map(artisan_api::ProjectId::from),
            },
            Route::Settings(page) => crate::core::Screen::Settings(*page),
            Route::Computers => crate::core::Screen::Computers,
            Route::Usage => crate::core::Screen::Usage,
        })
    }

    pub(crate) fn shutdown(&mut self) {
        self.served.shutdown();
    }

    pub(crate) fn stop_machine(&mut self, id: &str) -> Result<(), UnknownMachine> {
        let server = self
            .served
            .machines
            .remove(id)
            .ok_or_else(|| UnknownMachine { id: id.to_owned() })?;
        stop(server);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/capture/scenario.rs"]
mod tests;
