mod cache;
use crate::core::account::watch::WatchPace;
use crate::core::runtime::AbortOnDropHandle;
use crate::core::{
    ForgeClient,
    access::{self, EntryGate},
    account::{Account, AccountEvent, LocalForge},
    client::{ForgeFault, ForgeName},
    config_file::{ReadConfigError, UpdateConfigError},
    delivery::{AdmissionOrder, Delivery},
    host::{HostData, HostEvent, HostInstance, ThreadChange},
    hosts::{EditorFiles, HostConfig, HostId, HostKind, HostsFile},
    mcp_sign_in::{McpEvent, McpSignIn, McpSignIns},
    runtime::runtime,
    screen::{Screen, SettingsPage},
    services::{self, Services},
    settings::{SetSettingError, Settings},
    settings_writer::{SettingsSave, SettingsSaves},
    telemetry::Telemetry,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::core::{
    client::NewClientError,
    hosts::{self, IdentityError},
};
use aqua::mailbox::SendError;
use artisan_account::network::telemetry::TelemetryEvent;
use artisan_account::relay_client::{Redial, RelayClose};
use artisan_api::ForgePin;
#[cfg(not(target_arch = "wasm32"))]
use artisan_api::tls::Identities;
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    num::NonZeroUsize,
    time::Duration,
};

#[derive(Clone, Debug)]
pub enum CoreEvent {
    ScreenChanged,
    HostsChanged,
    SettingsChanged,
    AccessChanged,
    McpSignInChanged,
    OpenUrl(String),
    Account(AccountEvent),
    Host { host: HostId, event: HostEvent },
}

enum Dial {
    Opening {
        failures: u32,
        _task: AbortOnDropHandle<()>,
    },
    Waiting(RedialTimer),
    Held(RedialTimer),
    Removed,
    Refused,
}
struct RedialTimer {
    failures: u32,
    _timer: AbortOnDropHandle<()>,
}
struct Opened {
    id: HostId,
    generation: u64,
    outcome: DialOutcome,
}
enum DialOutcome {
    Finished(Result<(HostConfig, ForgeClient), DialError>),
    Due,
}

fn redial_delay(failures: u32) -> Duration {
    Duration::from_secs(2 * 2_u64.saturating_pow(failures.min(5))).min(Duration::from_secs(60))
}

#[derive(Debug, thiserror::Error)]
pub enum DialError {
    #[error("schedule reconnection to {host}")]
    Schedule {
        host: HostId,
        #[source]
        source: artisan_runtime::DeadlineError,
    },
    #[cfg(not(target_arch = "wasm32"))]
    #[error("this device has no identity to pair with {host}")]
    NoIdentity { host: HostId },
    #[cfg(not(target_arch = "wasm32"))]
    #[error("pair with this machine's Forge")]
    Pair(#[source] hosts::PairThisMachineError),
    #[cfg(not(target_arch = "wasm32"))]
    #[error("verify that {host} is still a Local Forge")]
    CheckLocal {
        host: HostId,
        #[source]
        source: super::AeError,
    },
    #[cfg(not(target_arch = "wasm32"))]
    #[error("connect to this machine's Forge {host}")]
    Client {
        host: HostId,
        #[source]
        source: NewClientError,
    },
    #[error("sign in first to connect to {label} through the Relay")]
    SignedOut { host: HostId, label: String },
    #[error("connect to {label} through the Relay")]
    Relay {
        host: HostId,
        label: String,
        #[source]
        source: Box<services::OpenRelayError>,
    },
    #[error("save the pairing with this machine's Forge {host}")]
    Save {
        host: HostId,
        #[source]
        source: UpdateConfigError,
    },
}

impl DialError {
    fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Relay { source, .. } => source.relay_close(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::NoIdentity { .. }
            | Self::Client { .. }
            | Self::CheckLocal { .. }
            | Self::Pair(_) => None,
            Self::SignedOut { .. } | Self::Schedule { .. } | Self::Save { .. } => None,
        }
    }

    fn redial(&self) -> Redial {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::NoIdentity { .. } | Self::Client { .. } | Self::CheckLocal { .. } => Redial::Stop,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Pair(_) => Redial::Backoff,
            Self::SignedOut { .. } | Self::Schedule { .. } => Redial::Stop,
            Self::Relay { source, .. } => match **source {
                services::OpenRelayError::Off { .. } => Redial::Stop,
                services::OpenRelayError::Key { .. }
                | services::OpenRelayError::Ticket { .. }
                | services::OpenRelayError::Dial { .. } => Redial::after(source.relay_close()),
            },
            Self::Save { .. } => Redial::Backoff,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("forget the pairing with {host}")]
pub struct RemoveHostError {
    host: HostId,
    #[source]
    source: UpdateConfigError,
}

#[derive(Debug, thiserror::Error)]
#[error("forget the rejected pairing with {host} before pairing again")]
pub struct PairAgainError {
    host: HostId,
    #[source]
    source: Box<UpdateConfigError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairAgain {
    Pairing,
    NeedsInvitation,
}

pub(crate) enum Effect {
    Core(CoreEvent),
    Account(AccountEvent),
    Mcp(McpEvent),
    Host(HostId, HostInstance, HostEvent),
}

impl Effect {
    const fn moves_lists(&self) -> bool {
        match self {
            Self::Host(_, _, event) => event.moves_lists(),
            Self::Core(_) | Self::Account(_) | Self::Mcp(_) => true,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Effects {
    queue: std::rc::Rc<std::cell::RefCell<VecDeque<Effect>>>,
    wake: aqua::mailbox::Sender<()>,
    draining: std::rc::Rc<std::cell::Cell<bool>>,
    state_revision: std::rc::Rc<std::cell::Cell<u64>>,
}
impl Effects {
    fn new(wake: aqua::mailbox::Sender<()>, draining: std::rc::Rc<std::cell::Cell<bool>>) -> Self {
        Self {
            queue: std::rc::Rc::default(),
            wake,
            draining,
            state_revision: std::rc::Rc::default(),
        }
    }
    fn enqueue(&self, effect: Effect) {
        if effect.moves_lists() {
            self.state_revision
                .set(self.state_revision.get().wrapping_add(1));
        }
        self.queue.borrow_mut().push_back(effect);
        if !self.draining.get() {
            match self.wake.send(()) {
                Ok(()) | Err(SendError::Full(()) | SendError::Closed(())) => {}
            }
        }
    }
    fn push(&self, event: CoreEvent) {
        self.enqueue(Effect::Core(event));
    }
    pub(crate) fn account(&self, event: AccountEvent) {
        self.enqueue(Effect::Account(event));
    }
    pub(crate) fn mcp(&self, event: McpEvent) {
        self.enqueue(Effect::Mcp(event));
    }
    pub(crate) fn host(&self, id: &HostId, instance: HostInstance, event: HostEvent) {
        self.enqueue(Effect::Host(id.clone(), instance, event));
    }
    fn pop(&self) -> Option<Effect> {
        self.queue.borrow_mut().pop_front()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    Background,
    Offline,
    Online(u64),
}

impl Network {
    pub(crate) const fn online(self) -> bool {
        matches!(self, Self::Online(_))
    }
}

pub struct Core {
    files: EditorFiles,
    #[cfg(not(target_arch = "wasm32"))]
    identities: Option<Identities>,
    pub(crate) settings: Settings,
    device_name: String,
    hosts: HashMap<HostId, HostData>,
    hosts_file: HostsFile,
    relay_configs: HashMap<HostId, HostConfig>,
    screen: Screen,
    sidebar_visible: bool,
    workspace_host: Option<HostId>,
    back: Vec<Screen>,
    before_daemon: Option<Vec<Screen>>,
    pending_screen: Option<Screen>,
    visited: Vec<super::host::ThreadHold>,
    gate: EntryGate,
    account: Account,
    image_assets: Option<aqua::images::ImageAssets>,
    mcp_sign_ins: McpSignIns,
    wake: aqua::mailbox::Mailbox<()>,
    opened: Delivery<Opened>,
    saves: SettingsSaves,
    pub(super) setting_calls: Vec<crate::core::agent_calls::SettingCall>,
    admission: AdmissionOrder,
    dials: HashMap<HostId, Dial>,
    #[cfg(not(target_arch = "wasm32"))]
    certificate_moves: HashMap<HostId, AbortOnDropHandle<()>>,
    dial_generations: HashMap<HostId, u64>,
    events: Effects,
    draining: std::rc::Rc<std::cell::Cell<bool>>,
    cache: cache::Cache,
    prefetched: StartupPrefetch,
    telemetry: Telemetry,
    model_groups: super::OpenModelGroups,
}

#[derive(Debug)]
struct PrefetchedHost {
    address: String,
    fingerprint: ForgePin,
    client: ForgeClient,
}

#[derive(Debug, Default)]
pub struct StartupPrefetch {
    hosts: std::sync::Arc<std::sync::Mutex<HashMap<HostId, PrefetchedHost>>>,
    _task: Option<AbortOnDropHandle<()>>,
}

impl StartupPrefetch {
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn start(files: EditorFiles) -> Self {
        let hosts = std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
        let target = std::sync::Arc::clone(&hosts);
        let task = runtime().spawn(async move {
            let Some(profile) = Account::saved_cloud_profile(&files) else {
                return;
            };
            let identities = match files.existing_identities() {
                Ok(Some(identities)) => identities,
                Ok(None) => return,
                Err(error) => {
                    tracing::debug!(
                        error = %::diagnostics::chain(&error),
                        "skipped startup prefetch: identity could not be read"
                    );
                    return;
                }
            };
            let hosts_file = match files.hosts() {
                Ok(hosts_file) => hosts_file,
                Err(error) => {
                    tracing::debug!(
                        error = %::diagnostics::chain(&error),
                        "skipped startup prefetch: hosts could not be read"
                    );
                    return;
                }
            };
            for config in hosts_file.hosts {
                if access::live_machine(&profile, &config.id.0).is_none()
                    || !matches!(config.kind, HostKind::Local | HostKind::Wsl { .. })
                {
                    continue;
                }
                let client = match hosts::client_of(&config, &identities) {
                    Ok(client) => client,
                    Err(error) => {
                        tracing::debug!(
                            host = %config.id,
                            error = %::diagnostics::chain(&error),
                            "skipped startup prefetch for host"
                        );
                        continue;
                    }
                };
                client.prefetch_state();
                target
                    .lock()
                    .expect("invariant: startup prefetch map mutex is never poisoned")
                    .insert(
                        config.id,
                        PrefetchedHost {
                            address: config.address,
                            fingerprint: config.fingerprint,
                            client,
                        },
                    );
            }
        });
        Self {
            hosts,
            _task: Some(AbortOnDropHandle::new(task)),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn take(&self, id: &HostId, address: &str, fingerprint: &ForgePin) -> Option<ForgeClient> {
        let mut guard = self
            .hosts
            .lock()
            .expect("invariant: startup prefetch map mutex is never poisoned");
        let matches = guard
            .get(id)
            .is_some_and(|entry| entry.address == address && entry.fingerprint == *fingerprint);
        matches
            .then(|| guard.remove(id).map(|entry| entry.client))
            .flatten()
    }
}

struct DrainGuard(std::rc::Rc<std::cell::Cell<bool>>);
impl Drop for DrainGuard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OpenCoreError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error("open this device's identity")]
    Identity(#[source] IdentityError),
    #[error("read the paired Forges")]
    Hosts(#[source] ReadConfigError),
}

impl Core {
    pub fn clock(&self) -> &crate::core::clock::Clock {
        &self.account.services().clock
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_services(files: EditorFiles, services: Services) -> Result<Self, OpenCoreError> {
        Self::with_services_and_prefetch(files, services, StartupPrefetch::empty())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_services_and_prefetch(
        files: EditorFiles,
        services: Services,
        prefetched: StartupPrefetch,
    ) -> Result<Self, OpenCoreError> {
        let identities = files.identities().map_err(OpenCoreError::Identity)?;
        let hosts_file = files.hosts().map_err(OpenCoreError::Hosts)?;
        Ok(Self::assemble(
            files,
            services,
            Some(identities),
            hosts_file,
            prefetched,
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn init_with_prefetch(
        files: EditorFiles,
        prefetched: StartupPrefetch,
    ) -> (Self, Vec<OpenCoreError>) {
        let mut failures = Vec::new();
        let identities = match files.identities() {
            Ok(identities) => Some(identities),
            Err(error) => {
                failures.push(OpenCoreError::Identity(error));
                None
            }
        };
        let hosts_file = match files.hosts() {
            Ok(hosts) => hosts,
            Err(error) => {
                failures.push(OpenCoreError::Hosts(error));
                HostsFile::default()
            }
        };
        for failure in &failures {
            tracing::error!(error = %::diagnostics::chain(failure), "opening the Editor's files");
        }
        (
            Self::assemble(
                files,
                Services::installed(),
                identities,
                hosts_file,
                prefetched,
            ),
            failures,
        )
    }
    #[cfg(target_arch = "wasm32")]
    pub fn init(files: EditorFiles) -> (Self, Vec<OpenCoreError>) {
        (
            Self::assemble(
                files,
                Services::installed(),
                HostsFile::default(),
                StartupPrefetch::empty(),
            ),
            Vec::new(),
        )
    }
    fn assemble(
        files: EditorFiles,
        services: Services,
        #[cfg(not(target_arch = "wasm32"))] identities: Option<Identities>,
        hosts_file: HostsFile,
        prefetched: StartupPrefetch,
    ) -> Self {
        let settings = Settings::read(files.settings());
        if let Some(error) = settings.unreadable() {
            tracing::error!(
                error = %::diagnostics::chain(error),
                "settings.json is unreadable; keeping it and blocking saves until it is recovered"
            );
        }
        let wake = aqua::mailbox::Mailbox::new(NonZeroUsize::MIN);
        let admission = AdmissionOrder::default();
        let draining = std::rc::Rc::new(std::cell::Cell::new(false));
        let events = Effects::new(wake.sender(), std::rc::Rc::clone(&draining));
        let account = Account::new(
            files.clone(),
            services,
            wake.sender(),
            admission.clone(),
            events.clone(),
        );
        let gate = account.entry_gate();
        let mcp_sign_ins = McpSignIns::new(wake.sender(), admission.clone(), events.clone());
        let opened = Delivery::with_order(
            NonZeroUsize::new(64).expect("invariant: the dial delivery capacity is non-zero"),
            wake.sender(),
            admission.clone(),
        );
        let model_groups = super::model_groups::load(&files);
        let saves = SettingsSaves::new(files.clone(), wake.sender(), admission.clone(), &settings);
        let telemetry = Telemetry::open(
            &files,
            &settings,
            account.http().clone(),
            account.services().reporting,
        );
        let mut core = Self {
            files,
            #[cfg(not(target_arch = "wasm32"))]
            identities,
            settings,
            device_name: device_name(),
            hosts: HashMap::new(),
            hosts_file,
            relay_configs: HashMap::new(),
            screen: Screen::Home,
            sidebar_visible: false,
            workspace_host: None,
            back: Vec::new(),
            before_daemon: None,
            pending_screen: None,
            visited: Vec::new(),
            gate,
            account,
            image_assets: None,
            mcp_sign_ins,
            wake,
            opened,
            saves,
            setting_calls: Vec::new(),
            admission,
            dials: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            certificate_moves: HashMap::new(),
            dial_generations: HashMap::new(),
            events,
            draining,
            cache: cache::Cache::new(),
            prefetched,
            telemetry,
            model_groups,
        };
        core.reconcile();
        core
    }
    pub fn set_image_assets(&mut self, assets: aqua::images::ImageAssets) {
        self.hosts
            .values_mut()
            .for_each(|host| host.set_image_assets(assets.clone()));
        self.image_assets = Some(assets);
    }
    pub fn wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        &self.wake
    }

    pub fn pending_work(&self) -> usize {
        let admission = self.admission.clone();
        admission.inspect(|| {
            let admitted = self.account.admitted()
                + self.mcp_sign_ins.admitted()
                + self.opened.admitted()
                + self.saves.admitted()
                + self.hosts.values().map(HostData::admitted).sum::<usize>();
            let opening = self
                .dials
                .values()
                .filter(|dial| matches!(dial, Dial::Opening { .. }))
                .count();
            admitted + opening + self.events.queue.borrow().len()
        })
    }
    pub const fn files(&self) -> &EditorFiles {
        &self.files
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub const fn identities(&self) -> Option<&Identities> {
        self.identities.as_ref()
    }
    pub const fn settings(&self) -> &Settings {
        &self.settings
    }
    pub const fn telemetry(&self) -> &Telemetry {
        &self.telemetry
    }
    pub fn device_name(&self) -> &str {
        &self.device_name
    }
    pub fn account(&self) -> &Account {
        &self.account
    }
    pub fn account_mut(&mut self) -> &mut Account {
        &mut self.account
    }
    pub fn entry_gate(&self) -> &EntryGate {
        &self.gate
    }
    pub fn screen(&self) -> &Screen {
        &self.screen
    }
    pub fn hosts(&self) -> impl Iterator<Item = (&HostConfig, &HostData)> {
        let ready = self.gate.open();
        self.hosts_file
            .hosts
            .iter()
            .chain(self.relay_configs.values())
            .filter_map(|config| self.hosts.get(&config.id).map(|host| (config, host)))
            .filter(move |_| ready)
    }
    pub fn host(&self, id: &HostId) -> Option<&HostData> {
        self.hosts()
            .find(|(config, _)| &config.id == id)
            .map(|(_, host)| host)
    }
    pub(super) fn host_any(&self, id: &HostId) -> Option<&HostData> {
        self.hosts.get(id)
    }
    pub fn host_mut(&mut self, id: &HostId) -> Option<&mut HostData> {
        if !self.gate.open() || !self.is_paired(id) {
            return None;
        }
        self.hosts.get_mut(id)
    }
    pub fn host_if_instance(&self, id: &HostId, instance: HostInstance) -> Option<&HostData> {
        self.host(id).filter(|host| host.instance() == instance)
    }
    pub fn source_provider(
        &self,
        id: &HostId,
        instance: HostInstance,
    ) -> Option<super::host::ScopedSourceProvider> {
        self.host_if_instance(id, instance)
            .map(HostData::source_provider)
    }
    pub fn host_mut_if_instance(
        &mut self,
        id: &HostId,
        instance: HostInstance,
    ) -> Option<&mut HostData> {
        self.host_mut(id).filter(|host| host.instance() == instance)
    }
    #[cfg(target_arch = "wasm32")]
    pub fn opening_forge(&self) -> bool {
        self.dials
            .values()
            .any(|dial| matches!(dial, Dial::Opening { .. }))
    }
    pub fn machine_live(&self, machine_id: &str) -> bool {
        self.hosts
            .get(&HostId(machine_id.to_owned()))
            .is_some_and(HostData::is_live)
    }
    pub fn machine_relay_disabled(&self, id: &HostId) -> bool {
        !self.account.relay_enabled() && !self.hosts.contains_key(id) && !self.dials_directly(id)
    }

    pub fn machine_connecting(&self, machine_id: &str) -> bool {
        let id = HostId(machine_id.to_owned());
        matches!(self.dials.get(&id), Some(Dial::Opening { .. }))
            || self.hosts.get(&id).is_some_and(|host| {
                matches!(
                    host.status,
                    super::ConnectionStatus::Connecting
                        | super::ConnectionStatus::Reconnecting { .. }
                )
            })
    }

    pub fn machine_path(&self, machine_id: &str) -> Option<super::ForgePath> {
        self.hosts
            .get(&HostId(machine_id.to_owned()))
            .filter(|host| host.is_live())
            .map(|host| host.client.path())
    }

    fn is_paired(&self, id: &HostId) -> bool {
        self.relay_configs.contains_key(id)
            || self.hosts_file.hosts.iter().any(|host| &host.id == id)
    }
    pub fn conversation_priority<'h>(
        &self,
        host: &'h HostData,
        project: &artisan_api::ProjectId,
    ) -> impl Ord + use<'h> {
        let id = &project.conversation();
        let selected = matches!(
            self.workspace_screen(),
            Screen::Thread {host: current, thread} if current == &host.id && thread == id
        );
        let history = host
            .settings
            .daemon_board()
            .last_message
            .get(project)
            .copied();
        (
            selected,
            history.is_some(),
            host.is_live(),
            host.is_waiting(id) || host.pending_worker(id).is_some(),
            host.is_working(id),
            history,
            host.can_open_conversation(id),
            std::cmp::Reverse(&host.id),
        )
    }

    pub fn daemon_host(&self) -> Option<&HostData> {
        let personal = artisan_api::ProjectId::scratch();
        self.hosts()
            .map(|(_, host)| host)
            .filter(|host| host.switch(super::HostSwitch::Daemon))
            .max_by_key(|host| self.conversation_priority(host, &personal))
    }

    pub fn daemon_enabled(&self) -> bool {
        self.hosts()
            .any(|(_, host)| host.switch(super::HostSwitch::Daemon))
    }

    pub fn reconcile_daemon(&mut self) -> bool {
        let enabled = self.daemon_enabled();
        if !self.gate.open() || enabled == self.before_daemon.is_some() {
            return false;
        }
        let target = if enabled {
            let shown = self.workspace_screen().clone();
            let mut history = std::mem::take(&mut self.back);
            while matches!(history.last(), Some(Screen::Settings(_))) {
                history.pop();
            }
            if history.last() != Some(&shown) && !matches!(shown, Screen::Settings(_)) {
                history.push(shown.clone());
            }
            self.before_daemon = Some(history);
            if matches!(shown,Screen::Thread{ref thread,..} if thread.is_daemon()) {
                shown
            } else {
                Screen::Home
            }
        } else {
            let mut history = self
                .before_daemon
                .take()
                .expect("invariant: leaving Daemon restores the saved navigation stack");
            history.retain(|entry| {
                entry.host().is_none_or(|host| self.host(host).is_some())
                    && !entry.thread().is_some_and(artisan_api::ThreadId::is_daemon)
            });
            let restore = history.pop().unwrap_or(Screen::Home);
            self.back = history;
            self.landing(restore)
        };
        if let Screen::Thread { host, thread } = &target
            && let Some(data) = self.host_mut(host)
        {
            data.ensure_thread(thread);
        }
        self.show(target);
        self.screen_changed();
        true
    }

    pub fn load_daemon_projects(&mut self) {
        let now = self.clock().now();
        for host in self
            .hosts
            .values_mut()
            .filter(|host| host.switch(super::HostSwitch::Daemon) && host.is_live())
        {
            let projects = host
                .projects
                .values()
                .filter(|project| !project.removed && !project.id.is_scratch())
                .map(|project| project.id.clone())
                .collect::<Vec<_>>();
            for id in projects {
                if host.repository_standing(&id).wants_read(now) {
                    host.load_repository(&id, false);
                }
                host.load_project_icon(&id);
            }
        }
    }

    pub fn active_host(&self) -> Option<&HostData> {
        let active = self
            .workspace_host
            .as_ref()
            .and_then(|id| self.host(id))
            .or_else(|| self.hosts_file.last.as_ref().and_then(|id| self.host(id)))
            .or_else(|| self.hosts().next().map(|(_, host)| host));
        if self.daemon_enabled()
            && (matches!(self.workspace_screen(), Screen::Home)
                || active.is_none_or(|host| !host.switch(super::HostSwitch::Daemon)))
        {
            self.daemon_host()
        } else {
            active
        }
    }
    pub fn set_sidebar_visible(&mut self, visible: bool) {
        if self.sidebar_visible != visible {
            self.sidebar_visible = visible;
            self.refresh_subscriptions();
            self.events.push(CoreEvent::HostsChanged);
            self.opened.wake();
        }
    }

    #[must_use]
    pub const fn sidebar_visible(&self) -> bool {
        self.sidebar_visible || matches!(self.screen, Screen::Settings(_))
    }

    fn refresh_subscriptions(&self) {
        use super::connection::Demand;
        let selected = self
            .screen
            .host()
            .or_else(|| self.active_host().map(|host| &host.id));
        let daemon = self.daemon_enabled();
        self.hosts.values().for_each(|host| {
            let demand = if self.account.network == Network::Offline {
                Demand::Offline
            } else if !self.gate.open() || !self.account.network.online() {
                Demand::Paused
            } else if selected == Some(&host.id) {
                match self.screen {
                    Screen::Thread { .. } => Demand::Conversation,
                    Screen::RemoteDesktop { .. } => Demand::Desktop,
                    Screen::Home
                    | Screen::NewThread { .. }
                    | Screen::Settings(_)
                    | Screen::Marketplace
                    | Screen::Usage
                    | Screen::Computers => Demand::Workspace,
                }
            } else if daemon {
                Demand::Workspace
            } else if self.sidebar_visible() {
                Demand::Sidebar
            } else {
                Demand::Activity
            };
            host.set_demand(demand);
        });
    }

    fn screen_changed(&mut self) {
        self.hold_visited_threads();
        self.events.push(CoreEvent::ScreenChanged);
    }

    fn hold_visited_threads(&mut self) {
        let visited: BTreeSet<_> = self
            .back
            .iter()
            .chain(self.before_daemon.iter().flatten())
            .chain([&self.screen])
            .filter_map(|screen| screen.host().zip(screen.thread()))
            .collect();
        self.visited = visited
            .into_iter()
            .filter_map(|(host, thread)| Some(self.hosts.get_mut(host)?.hold_thread(thread)))
            .collect();
    }

    fn show(&mut self, screen: Screen) -> Screen {
        if matches!(self.screen, Screen::Settings(_)) && self.screen != screen {
            self.hosts
                .values_mut()
                .for_each(HostData::dismiss_browser_pairing);
        }
        if let Screen::Thread { host, .. } | Screen::NewThread { host, .. } = &screen {
            self.workspace_host = Some(host.clone());
            if self.hosts_file.last.as_ref() != Some(host) {
                let last = host.clone();
                match self.files.update_hosts(|file| file.last = Some(last)) {
                    Ok(file) => self.hosts_file = file,
                    Err(error) => tracing::warn!(
                        host = %host,
                        error = %::diagnostics::chain(&error),
                        "couldn't remember the last host"
                    ),
                }
            }
        }
        self.account.pace_machine_watch(WatchPace::on(&screen));
        let previous = std::mem::replace(&mut self.screen, screen);
        self.refresh_subscriptions();
        previous
    }
    fn landing(&self, screen: Screen) -> Screen {
        if self.gate == EntryGate::Local
            && matches!(
                screen,
                Screen::Computers
                    | Screen::RemoteDesktop { .. }
                    | Screen::Settings(SettingsPage::Hosts)
            )
        {
            return Screen::Settings(SettingsPage::Account);
        }
        if !self.gate.open() {
            return match screen {
                Screen::Settings(SettingsPage::Account) | Screen::Home => screen,
                Screen::Thread { .. }
                | Screen::NewThread { .. }
                | Screen::Settings(_)
                | Screen::Marketplace
                | Screen::Computers
                | Screen::RemoteDesktop { .. }
                | Screen::Usage => Screen::Home,
            };
        }
        if let Screen::Settings(page) = &screen
            && !page.available(self.daemon_enabled())
        {
            return Screen::Settings(SettingsPage::Experiments);
        }
        if self.daemon_enabled() {
            return match screen {
                Screen::NewThread {
                    host,
                    project: Some(project),
                } if self.host(&host).is_some_and(|data| {
                    data.switch(super::HostSwitch::Daemon)
                        && data
                            .projects
                            .get(&project)
                            .is_some_and(|item| !item.removed)
                        && data.can_open_conversation(&project.conversation())
                }) =>
                {
                    Screen::Thread {
                        host,
                        thread: project.conversation(),
                    }
                }
                Screen::NewThread { .. } => Screen::Home,
                other @ (Screen::Home
                | Screen::Thread { .. }
                | Screen::Settings(_)
                | Screen::Marketplace
                | Screen::Computers
                | Screen::RemoteDesktop { .. }
                | Screen::Usage) => other,
            };
        }
        match (screen, self.active_host()) {
            (Screen::Home, Some(host)) => Screen::NewThread {
                host: host.id.clone(),
                project: None,
            },
            (screen, _) => screen,
        }
    }
    pub fn navigate(&mut self, screen: Screen) {
        if !self.gate.open()
            && !matches!(
                screen,
                Screen::Home | Screen::Settings(SettingsPage::Account)
            )
        {
            self.pending_screen = Some(screen);
            return;
        }
        let screen = self.landing(screen);
        if let Screen::Thread { host, thread } = &screen
            && let Some(host) = self.hosts.get_mut(host)
        {
            host.ensure_thread(thread);
        }
        if screen == self.screen {
            return;
        }
        if matches!(screen, Screen::Computers)
            && matches!(self.screen, Screen::RemoteDesktop { .. })
            && matches!(self.back.last(), Some(Screen::Computers))
        {
            self.go_back();
            return;
        }
        let previous = self.show(screen);
        self.back.push(previous);
        self.screen_changed();
    }
    pub fn show_behind_settings(&mut self, screen: Screen) {
        if !matches!(self.screen, Screen::Settings(_)) {
            self.navigate(screen);
            return;
        }
        if let Screen::Thread { host, thread } = &screen
            && let Some(host) = self.hosts.get_mut(host)
        {
            host.ensure_thread(thread);
        }
        match self.workspace_index() {
            Some(index) => self.back[index] = screen,
            None => self.back.insert(0, screen),
        }
        self.screen_changed();
    }
    fn workspace_index(&self) -> Option<usize> {
        self.back
            .iter()
            .rposition(|screen| !matches!(screen, Screen::Settings(_)))
    }
    pub fn workspace_screen(&self) -> &Screen {
        if matches!(self.screen, Screen::Settings(_)) {
            self.workspace_index()
                .map_or(&self.screen, |index| &self.back[index])
        } else {
            &self.screen
        }
    }
    pub fn close_settings(&mut self) {
        if !matches!(self.screen, Screen::Settings(_)) {
            return;
        }
        if let Some(index) = self.workspace_index() {
            self.back.truncate(index + 1);
            self.go_back();
            return;
        }
        self.back.clear();
        let landing = self.landing(Screen::Home);
        self.show(landing);
        self.screen_changed();
    }
    pub fn go_back(&mut self) {
        if let Some(screen) = self.back.pop() {
            let landing = self.landing(screen);
            self.show(landing);
            if let Screen::Thread { host, thread } = &self.screen
                && let Some(host) = self.hosts.get_mut(host)
            {
                host.ensure_thread(thread);
            }
            self.screen_changed();
        }
    }
    pub fn set_setting(
        &mut self,
        key: &str,
        value: serde_json::Value,
    ) -> Result<(), SetSettingError> {
        let switched = value.as_bool().filter(|_| {
            artisan_api::setting_decl(key)
                .is_some_and(|decl| matches!(decl.kind, artisan_api::SettingKind::Bool))
        });
        let changed = self.settings.get(key) != Some(&value);
        self.put_setting(key, value)?;
        if let Some(on) = switched.filter(|_| changed) {
            self.telemetry.record(TelemetryEvent::SettingSwitched {
                setting: key.to_owned(),
                on,
            });
        }
        Ok(())
    }
    pub(crate) fn put_setting(
        &mut self,
        key: &str,
        value: serde_json::Value,
    ) -> Result<Option<u64>, SetSettingError> {
        let (key, value) = match (key, value) {
            ("dark_mode", serde_json::Value::Bool(dark))
                if self.settings.get("theme").is_some() =>
            {
                (
                    "theme",
                    super::ThemePreference::from_dark(dark).as_str().into(),
                )
            }
            (key, value) => (key, value),
        };
        if let Settings::Unreadable(source) = &self.settings {
            return Err(SetSettingError::Unreadable {
                key: key.to_owned(),
                source: std::sync::Arc::clone(source),
            });
        }
        if self.settings.get(key) == Some(&value) && self.settings.rejected(key).is_none() {
            return Ok(self.saves.pending_revision(key));
        }
        crate::core::settings::check(key, &value).map_err(|source| SetSettingError::Invalid {
            key: key.to_owned(),
            source,
        })?;
        self.account.publish_preference(key, &value);
        self.settings.put(key, Some(value.clone()));
        let revision = self.saves.submit(key.to_owned(), value);
        self.events.push(CoreEvent::SettingsChanged);
        Ok(Some(revision))
    }
    #[must_use]
    pub const fn model_groups(&self) -> &super::OpenModelGroups {
        &self.model_groups
    }
    pub fn remember_model_group(
        &mut self,
        engine: artisan_api::EngineId,
        name: String,
        open: bool,
    ) {
        self.model_groups
            .entry(engine)
            .or_default()
            .insert(name, open);
        super::model_groups::save(&self.files, &self.model_groups);
    }
    pub const fn settings_save(&self) -> &SettingsSave {
        self.saves.state()
    }
    pub fn reload_settings(&mut self) {
        self.settings = Settings::read(self.files.settings());
        self.saves.reload(&self.settings);
        if let Some(error) = self.settings.unreadable() {
            tracing::warn!(
                error = %::diagnostics::chain(error),
                "settings.json is still unreadable"
            );
        }
        self.events.push(CoreEvent::SettingsChanged);
    }
    pub fn remove_host(&mut self, id: &HostId) -> Result<(), RemoveHostError> {
        let file = self
            .files
            .update_hosts(|file| {
                file.hosts.retain(|known| &known.id != id);
                if file.last.as_ref() == Some(id) {
                    file.last = None;
                }
            })
            .map_err(|source| RemoveHostError {
                host: id.clone(),
                source,
            })?;
        self.hosts_file = file;
        self.forget_cached_host(id);
        self.disconnect_host(id);
        self.forget_navigation_to(std::slice::from_ref(id));
        self.events.push(CoreEvent::HostsChanged);
        Ok(())
    }
    pub fn pair_again(&mut self, id: &HostId) -> Result<PairAgain, PairAgainError> {
        let on_account = (self.account.is_local() && *id == HostId::local())
            || self
                .account
                .profile()
                .is_some_and(|profile| access::live_machine(profile, &id.0).is_some());
        if !on_account {
            return Ok(PairAgain::NeedsInvitation);
        }
        if self.hosts_file.hosts.iter().any(|known| &known.id == id) {
            self.hosts_file = self
                .files
                .update_hosts(|file| file.hosts.retain(|known| &known.id != id))
                .map_err(|source| PairAgainError {
                    host: id.clone(),
                    source: Box::new(source),
                })?;
        }
        self.disconnect_host(id);
        self.dial(id);
        self.events.push(CoreEvent::HostsChanged);
        Ok(PairAgain::Pairing)
    }
    pub fn mcp_sign_in(&self, host: &HostId, server: &str) -> Option<&McpSignIn> {
        let instance = self.host_any(host)?.instance();
        self.mcp_sign_ins.get(host, instance, server)
    }
    pub fn start_mcp_sign_in(
        &mut self,
        host: &HostId,
        server: &str,
        open: bool,
    ) -> tokio::sync::oneshot::Receiver<Result<String, crate::core::mcp_sign_in::StartMcpSignInError>>
    {
        if let Some((instance, client)) = self
            .host_any(host)
            .map(|host| (host.instance(), host.client.clone()))
        {
            return self.mcp_sign_ins.start(
                host.clone(),
                instance,
                server.to_owned(),
                client,
                open,
            );
        }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        sender
            .send(Err(
                crate::core::mcp_sign_in::StartMcpSignInError::Disconnected {
                    host: host.clone(),
                    server: server.to_owned(),
                },
            ))
            .expect("invariant: the sign-in answer's receiver is still held here");
        receiver
    }
    pub fn cancel_mcp_sign_in(&mut self, host: &HostId, server: &str) {
        if let Some(client) = self.host_any(host).map(|host| host.client.clone()) {
            self.mcp_sign_ins.cancel(host, server, client);
        }
    }

    pub fn update_editor(&self) -> Result<(), crate::core::AeError> {
        self.account.services().ae.detach(&["update", "--yes"])
    }
    #[must_use]
    pub const fn network_available(&self) -> bool {
        self.account.network.online()
    }

    pub fn set_network(&mut self, network: Network) -> bool {
        if self.account.network == network {
            return false;
        }
        if self.account.network.online() {
            self.dials.retain(|_, dial| matches!(dial, Dial::Refused));
            self.hosts
                .values()
                .for_each(|host| host.set_demand(super::connection::Demand::Paused));
            self.account.suspend_network();
        }
        self.account.network = network;
        if network.online() {
            self.account.resume_network();
            self.reconcile();
        }
        self.refresh_subscriptions();
        self.opened.wake();
        true
    }

    pub fn reconnect_now(&mut self) {
        if !self.account.network.online() {
            return;
        }
        self.account.check_machines();
        self.hosts
            .values()
            .filter(|host| !host.is_live())
            .for_each(HostData::retry_now);
        let waiting: Vec<(HostId, u32)> = self
            .dials
            .iter()
            .filter_map(|(id, dial)| match dial {
                Dial::Waiting(timer) => Some((id.clone(), timer.failures)),
                Dial::Opening { .. } | Dial::Held(_) | Dial::Removed | Dial::Refused => None,
            })
            .collect();
        for (id, failures) in waiting {
            self.dials.remove(&id);
            self.dial_after(&id, failures);
        }
    }
    pub fn connect_machine(&mut self, machine_id: &str) {
        let id = HostId(machine_id.to_owned());
        if let Some(host) = self.hosts.get(&id) {
            host.retry_manually();
            return;
        }
        self.dials.remove(&id);
        self.dial(&id);
    }
    fn dial(&mut self, id: &HostId) {
        self.dial_after(id, 0);
    }
    fn dial_after(&mut self, id: &HostId, failures: u32) {
        if !self.account.network.online()
            || self.hosts.contains_key(id)
            || self.dials.contains_key(id)
        {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.account.is_local() {
            if *id == HostId::local() {
                self.dial_direct(id, self.device_name.clone(), failures);
            }
            return;
        }
        let Some(profile) = self.account.profile() else {
            return;
        };
        let Some(machine) = access::live_machine(profile, &id.0).cloned() else {
            return;
        };
        let reading = self.account.reading_local_forge();
        if reading && !self.paired_directly(id) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.dials_directly(id) {
            self.dial_direct(id, machine.label, failures);
            return;
        }
        let account_id = profile.account_id.clone();
        if self.machine_relay_disabled(id) {
            return;
        }
        if let Err(error) = self.account.pin_machine_keys(&machine) {
            self.dials.insert(id.clone(), Dial::Refused);
            self.account.report(
                "Refused to connect: this computer's key changed since you first connected.",
                &error,
            );
            return;
        }
        let route = self.account.services().relay.clone();
        let http = self.account.http().clone();
        let session = self.account.session();
        self.start_dial(
            id,
            failures,
            open_through_relay(id.clone(), machine, account_id, session, route, http),
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn dial_direct(&mut self, id: &HostId, label: String, failures: u32) {
        let saved = self
            .hosts_file
            .hosts
            .iter()
            .find(|config| config.id == *id)
            .cloned();
        if let Some(config) = saved {
            if self.account.is_local()
                && (!hosts::on_device(&config.address)
                    || !matches!(config.kind, HostKind::Local | HostKind::Wsl { .. }))
            {
                self.dials.insert(id.clone(), Dial::Refused);
                self.account.report(
                    "Your Local Forge must run on this computer.",
                    &hosts::PairThisMachineError::OffDevice { host: id.clone() },
                );
            } else if self.account.is_local() {
                let pairing = self.pairing();
                self.start_dial(id, failures, async move {
                    pairing
                        .ae
                        .run(&["pair", "--local", "--standalone=verify"])
                        .await
                        .map_err(|source| DialError::CheckLocal {
                            host: config.id.clone(),
                            source,
                        })?;
                    pairing.reopen(config)
                });
            } else {
                self.dial_saved_direct(&config);
            }
            return;
        }
        let pairing = self.pairing();
        self.start_dial(id, failures, pairing.open(id.clone(), label));
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn pairing(&self) -> Pairing {
        Pairing {
            identities: self.identities.clone(),
            ae: self.account.services().ae.clone(),
            device_name: self.device_name.clone(),
        }
    }
    fn start_dial(
        &mut self,
        id: &HostId,
        failures: u32,
        connect: impl super::runtime::TaskFuture<Result<(HostConfig, ForgeClient), DialError>>,
    ) {
        let generation = self.next_dial_generation(id);
        let id = id.clone();
        let task_id = id.clone();
        let sender = self.opened.sender();
        let task = runtime().spawn(async move {
            let result = connect.await;
            sender
                .offer(Opened {
                    id: task_id,
                    generation,
                    outcome: DialOutcome::Finished(result),
                })
                .await;
        });
        self.dials.insert(
            id,
            Dial::Opening {
                failures,
                _task: AbortOnDropHandle::new(task),
            },
        );
    }
    fn finish_dial(&mut self, opened: Opened) {
        if self.dial_generations.get(&opened.id) != Some(&opened.generation)
            || !self.dials.contains_key(&opened.id)
        {
            return;
        }
        let failures = match self.dials.get(&opened.id) {
            Some(Dial::Opening { failures, .. }) => *failures,
            Some(Dial::Waiting(timer) | Dial::Held(timer)) => timer.failures,
            Some(Dial::Refused | Dial::Removed) | None => 0,
        };
        let result = match opened.outcome {
            DialOutcome::Due => {
                if matches!(
                    self.dials.get(&opened.id),
                    Some(Dial::Waiting(_) | Dial::Held(_))
                ) {
                    self.dials.remove(&opened.id);
                    self.dial_after(&opened.id, failures);
                }
                return;
            }
            DialOutcome::Finished(result) => result,
        };
        let (config, client) = match result {
            Ok(opened) => opened,
            Err(error) => {
                let fault = error.relay_close().and_then(ForgeFault::of_close);
                if failures == 0 || fault.is_some() {
                    let forge = self
                        .account
                        .profile()
                        .and_then(|profile| access::live_machine(profile, &opened.id.0))
                        .map_or(ForgeName::Unnamed, |machine| ForgeName::on(&machine.label));
                    self.account.report(
                        &fault.map_or_else(
                            || format!("Couldn't connect to {forge}."),
                            |fault| fault.sentence(&forge),
                        ),
                        &error,
                    );
                }
                tracing::warn!(
                    host = %opened.id,
                    failures,
                    error = %::diagnostics::chain(&error),
                    "couldn't open the connection to Forge"
                );
                let schedule = |delay| {
                    self.wait_to_redial(opened.id.clone(), opened.generation, failures, delay)
                };
                let backoff = redial_delay(failures);
                let dial = match error.redial() {
                    Redial::Backoff => Dial::Waiting(schedule(backoff)),
                    Redial::Hold => Dial::Held(schedule(
                        backoff.max(artisan_account::relay_client::HELD_REDIAL),
                    )),
                    Redial::Stop if fault == Some(ForgeFault::Removed) => Dial::Removed,
                    Redial::Stop => Dial::Refused,
                };
                self.dials.insert(opened.id, dial);
                if fault == Some(ForgeFault::Removed) {
                    self.account.check_machines();
                }
                return;
            }
        };
        if matches!(config.kind, HostKind::Account { .. }) {
            self.relay_configs.insert(opened.id.clone(), config.clone());
        } else if !self.hosts_file.hosts.contains(&config) {
            let saved = self.files.update_hosts(|file| {
                file.hosts.retain(|known| known.id != config.id);
                file.hosts.push(config.clone());
            });
            match saved {
                Ok(file) => self.hosts_file = file,
                Err(source) => {
                    let error = DialError::Save {
                        host: opened.id.clone(),
                        source,
                    };
                    tracing::error!(
                        host = %opened.id,
                        error = %::diagnostics::chain(&error),
                        "couldn't save the pairing with this machine's Forge"
                    );
                    self.dials.insert(opened.id, Dial::Refused);
                    self.account.report(
                        "Couldn't save the pairing with this machine's Forge.",
                        &error,
                    );
                    return;
                }
            }
        }
        self.dials.remove(&opened.id);
        self.attach_host(&config, client);
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn dial_saved_direct(&mut self, config: &HostConfig) {
        let result = match self.identities.as_ref() {
            Some(identities) => {
                match self
                    .prefetched
                    .take(&config.id, &config.address, &config.fingerprint)
                {
                    Some(client) => Ok(client),
                    None => {
                        hosts::client_of(config, identities).map_err(|source| DialError::Client {
                            host: config.id.clone(),
                            source,
                        })
                    }
                }
            }
            None => Err(DialError::NoIdentity {
                host: config.id.clone(),
            }),
        };
        match result {
            Ok(client) => self.attach_host(config, client),
            Err(error) => {
                self.dials.insert(config.id.clone(), Dial::Refused);
                self.account
                    .report("Couldn't connect to this Forge.", &error);
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn finish_moving_to_ml_dsa(&mut self, config: &HostConfig, client: &ForgeClient) {
        if !matches!(config.kind, HostKind::Local | HostKind::Wsl { .. })
            || self.certificate_moves.contains_key(&config.id)
        {
            return;
        }
        let pairing = self.pairing();
        let (files, client, saved) = (self.files.clone(), client.clone(), config.clone());
        let task = runtime().spawn(async move {
            let host = saved.id.clone();
            let moved = match (&saved.fingerprint, &pairing.identities) {
                (ForgePin::Classical(_), _) => pairing.move_to_ml_dsa(files, saved).await,
                (ForgePin::MlDsa(_), Some(identities)) => client
                    .retire_certificate(&identities.classical.certificate)
                    .await
                    .map_err(|source| MoveCertificateError::Retire {
                        host: saved.id,
                        source,
                    }),
                (ForgePin::MlDsa(_), None) => {
                    Err(MoveCertificateError::NoIdentity { host: saved.id })
                }
            };
            if let Err(error) = moved {
                tracing::info!(
                    %host,
                    error = %::diagnostics::chain(&error),
                    "the move to ML-DSA certificates waits for the next start"
                );
            }
        });
        self.certificate_moves
            .insert(config.id.clone(), AbortOnDropHandle::new(task));
    }
    fn attach_host(&mut self, config: &HostConfig, client: ForgeClient) {
        #[cfg(not(target_arch = "wasm32"))]
        self.finish_moving_to_ml_dsa(config, &client);
        let id = config.id.clone();
        let mut host = HostData::new(
            config,
            self.load_snapshot(&id),
            client,
            self.wake.sender(),
            self.admission.clone(),
            self.events.clone(),
            self.account.services(),
        );
        host.set_pairing(&config.kind, &config.address);
        if let Some(assets) = &self.image_assets {
            host.set_image_assets(assets.clone());
        }
        if self.hosts.insert(id.clone(), host).is_some() {
            self.mcp_sign_ins.end_host(&id);
        }
        self.follow_machine_names();
        self.hold_visited_threads();
        self.refresh_subscriptions();
        self.events.push(CoreEvent::HostsChanged);
    }
    fn next_dial_generation(&mut self, id: &HostId) -> u64 {
        let generation = self.dial_generations.entry(id.clone()).or_default();
        *generation += 1;
        *generation
    }
    fn wait_to_redial(
        &self,
        id: HostId,
        generation: u64,
        failures: u32,
        delay: Duration,
    ) -> RedialTimer {
        let sender = self.opened.sender();
        let timer = runtime().spawn(async move {
            let outcome = match artisan_runtime::sleep(delay).await {
                Ok(()) => DialOutcome::Due,
                Err(source) => DialOutcome::Finished(Err(DialError::Schedule {
                    host: id.clone(),
                    source,
                })),
            };
            sender
                .offer(Opened {
                    id,
                    generation,
                    outcome,
                })
                .await;
        });
        RedialTimer {
            failures: failures.saturating_add(1),
            _timer: AbortOnDropHandle::new(timer),
        }
    }
    fn paired_directly(&self, id: &HostId) -> bool {
        self.hosts_file.hosts.iter().any(|config| {
            config.id == *id && matches!(config.kind, HostKind::Local | HostKind::Wsl { .. })
        })
    }
    #[cfg(target_arch = "wasm32")]
    const fn dials_directly(&self, _id: &HostId) -> bool {
        false
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn dials_directly(&self, id: &HostId) -> bool {
        (self.account.is_local() && *id == HostId::local())
            || matches!(self.account.local_forge(), LocalForge::Enrolled { machine_id } if machine_id == id.0)
            || (self.account.reading_local_forge() && self.paired_directly(id))
    }
    fn disconnect_host(&mut self, id: &HostId) {
        #[cfg(not(target_arch = "wasm32"))]
        self.certificate_moves.remove(id);
        self.relay_configs.remove(id);
        self.mcp_sign_ins.end_host(id);
        if let Some(host) = self.hosts.remove(id) {
            host.close();
        }
        self.dials.remove(id);
    }

    fn drop_hosts(&mut self, ids: &[HostId]) {
        if ids.is_empty() {
            return;
        }
        for id in ids {
            self.forget_cached_host(id);
            self.disconnect_host(id);
        }
        self.forget_navigation_to(ids);
        self.refresh_subscriptions();
        self.events.push(CoreEvent::HostsChanged);
    }
    fn forget_navigation_to(&mut self, ids: &[HostId]) {
        let elsewhere = |screen: &Screen| screen.host().is_none_or(|host| !ids.contains(host));
        self.back.retain(elsewhere);
        self.pending_screen = self.pending_screen.take().filter(elsewhere);
        if self
            .workspace_host
            .as_ref()
            .is_some_and(|host| ids.contains(host))
        {
            self.workspace_host = None;
        }
        if !elsewhere(&self.screen) {
            let landing = self.landing(Screen::Home);
            self.show(landing);
            self.screen_changed();
        }
    }
    fn follow_machine_names(&mut self) {
        let machines = self.account.machines();
        let saved_under_old_name = machines.iter().any(|machine| {
            self.hosts_file
                .hosts
                .iter()
                .any(|config| config.id.0 == machine.id && config.name != machine.label)
        });
        if saved_under_old_name {
            let saved = self.files.update_hosts(|file| {
                for config in &mut file.hosts {
                    if let Some(machine) = machines.iter().find(|known| known.id == config.id.0) {
                        config.name.clone_from(&machine.label);
                    }
                }
            });
            match saved {
                Ok(file) => self.hosts_file = file,
                Err(error) => tracing::warn!(
                    error = %::diagnostics::chain(&error),
                    "couldn't save the new names of this account's computers"
                ),
            }
        }
        let mut renamed = false;
        for machine in machines {
            let id = HostId(machine.id);
            if let Some(config) = self.relay_configs.get_mut(&id) {
                config.name.clone_from(&machine.label);
            }
            if let Some(host) = self.hosts.get_mut(&id) {
                renamed |= host.rename(&machine.label);
            }
        }
        if renamed {
            self.events.push(CoreEvent::HostsChanged);
        }
    }
    fn reconcile(&mut self) {
        let gate = self.account.entry_gate();
        if !gate.open() {
            self.hosts
                .values()
                .for_each(HostData::revoke_source_providers);
            self.mcp_sign_ins.end_all();
        }
        self.gate = gate.clone();
        self.reconcile_cache();
        if gate == EntryGate::Local {
            let local = HostId::local();
            let stale: Vec<_> = self
                .hosts
                .keys()
                .filter(|id| **id != local)
                .cloned()
                .collect();
            self.dials.retain(|id, _| *id == local);
            self.drop_hosts(&stale);
            self.dial(&local);
            self.events.push(CoreEvent::AccessChanged);
            return;
        }
        let Some(profile) = self.account.profile().cloned() else {
            let ids: Vec<_> = self.hosts.keys().cloned().collect();
            self.dials.clear();
            self.drop_hosts(&ids);
            self.events.push(CoreEvent::AccessChanged);
            return;
        };
        let relay_enabled = self.account.relay_enabled();
        let stale: Vec<_> = self
            .hosts
            .keys()
            .filter(|id| {
                **id == HostId::local()
                    || profile
                        .machines
                        .iter()
                        .any(|machine| machine.id == id.0 && machine.revoked_at.is_some())
                    || (self.relay_configs.contains_key(*id)
                        && (!relay_enabled
                            || access::live_machine(&profile, &id.0)
                                .is_none_or(|machine| !self.account.trusts_machine_keys(machine))))
            })
            .cloned()
            .collect();
        self.drop_hosts(&stale);
        let unreachable: Vec<_> = self
            .dials
            .keys()
            .filter(|id| {
                access::live_machine(&profile, &id.0).is_none()
                    || (!relay_enabled && !self.dials_directly(id))
            })
            .cloned()
            .collect();
        for id in &unreachable {
            self.dials.remove(id);
        }
        if let LocalForge::Enrolled { machine_id } = self.account.local_forge() {
            self.dial(&HostId(machine_id));
        }
        for machine in access::live_machines(&profile) {
            self.dial(&HostId(machine.id.clone()));
        }
        if let Some(screen) = self.pending_screen.take() {
            self.navigate(screen);
        }
        self.follow_machine_names();
        self.refresh_subscriptions();
        self.events.push(CoreEvent::AccessChanged);
    }
    pub fn drain_with(&mut self, receive: impl FnMut(&mut Self, CoreEvent)) {
        if self.drain_step(receive) {
            self.opened.wake();
        }
    }
    pub fn wake(&self) {
        self.opened.wake();
    }
    #[must_use]
    pub fn state_revision(&self) -> u64 {
        self.events.state_revision.get()
    }
    pub fn drain_step(&mut self, mut receive: impl FnMut(&mut Self, CoreEvent)) -> bool {
        if self.draining.replace(true) {
            return true;
        }
        let _guard = DrainGuard(std::rc::Rc::clone(&self.draining));
        self.wake.drain();
        self.dispatch_events(&mut receive);
        let admission = self.admission.clone();
        let next = admission.inspect(|| {
            let mut next: Option<(u64, Source)> = None;
            let mut consider = |sequence: Option<u64>, source: Source| {
                if let Some(sequence) = sequence
                    && next.as_ref().is_none_or(|(first, _)| sequence < *first)
                {
                    next = Some((sequence, source));
                }
            };
            consider(self.account.peek_order(), Source::Account);
            consider(self.mcp_sign_ins.peek_order(), Source::Mcp);
            consider(self.opened.peek_order(), Source::Opened);
            consider(self.saves.peek_order(), Source::Saved);
            self.hosts
                .iter_mut()
                .for_each(|(id, host)| consider(host.peek_order(), Source::Host(id.clone())));
            next
        });
        match next.map(|(_, source)| source) {
            Some(Source::Account) => self.deliver_account(&mut receive),
            Some(Source::Mcp) => self.mcp_sign_ins.drain(),
            Some(Source::Opened) => {
                if let Some(opened) = self.opened.drain_one() {
                    self.finish_dial(opened);
                }
            }
            Some(Source::Saved) => {
                if let Some(settled) = self.saves.settle(&mut self.settings) {
                    if settled.changed {
                        self.events.push(CoreEvent::SettingsChanged);
                    }
                    self.answer_setting_calls(&settled);
                }
            }
            Some(Source::Host(id)) => self.deliver_host(&id),
            None => {}
        }
        self.dispatch_events(&mut receive);
        self.admitted_pending()
    }
    fn admitted_pending(&mut self) -> bool {
        let admission = self.admission.clone();
        admission.inspect(|| {
            self.account.peek_order().is_some()
                || self.mcp_sign_ins.peek_order().is_some()
                || self.opened.peek_order().is_some()
                || self.saves.peek_order().is_some()
                || self
                    .hosts
                    .values_mut()
                    .any(|host| host.peek_order().is_some())
        })
    }
    fn deliver_account(&mut self, receive: &mut impl FnMut(&mut Self, CoreEvent)) {
        let before = self.account.fleet().map(|state| state.revision);
        let gate = self.account.entry_gate();
        let acknowledgement = self.account.drain();
        if let Some(fleet) = self.account.fleet()
            && (Some(fleet.revision) != before || gate != self.account.entry_gate())
        {
            for (key, value) in self.account.editor_preferences(fleet) {
                if key == "dark_mode" && self.settings.get("theme").is_some() {
                    continue;
                }
                if let Err(error) = self.put_setting(key, value) {
                    self.account
                        .report("Couldn't apply an Editor preference.", &error);
                }
            }
        }
        self.dispatch_events(receive);
        drop(acknowledgement);
    }
    #[must_use]
    pub fn curated_models(&self, host: &HostData) -> bool {
        match host.setting(artisan_api::CURATED_MODELS_KEY) {
            Some(_) => host.switch(super::HostSwitch::CuratedModels),
            None => self
                .settings
                .retired_curation()
                .unwrap_or_else(|| host.switch(super::HostSwitch::CuratedModels)),
        }
    }
    fn hand_over_curation(&mut self, id: &HostId) {
        let Some(curated) = self.settings.retired_curation() else {
            return;
        };
        if let Some(host) = self.hosts.get_mut(id) {
            host.hand_over_curation(curated);
        }
        let held_by_every_connected_forge = self
            .hosts
            .values()
            .all(|host| host.setting(artisan_api::CURATED_MODELS_KEY).is_some());
        let still_connecting = self.dials.iter().any(|(id, dial)| {
            !self.hosts.contains_key(id) && !matches!(dial, Dial::Refused | Dial::Removed)
        });
        if held_by_every_connected_forge && !still_connecting {
            self.settings.retire_curation();
            for key in super::settings::RETIRED_CURATION_KEYS {
                self.saves.remove(key.to_owned());
            }
        }
    }
    fn deliver_host(&mut self, id: &HostId) {
        if let Some(host) = self.hosts.get_mut(id) {
            host.drain();
            for event in host.take_telemetry() {
                self.telemetry.record(event);
            }
            let snapshot = host.take_unsaved_snapshot();
            let choices = host.take_choices();
            if !choices.is_empty() {
                self.account.publish_host_preferences(&id.0, |preferences| {
                    for config in choices {
                        preferences.remember_model(&config);
                    }
                });
            }
            if let Some(snapshot) = snapshot {
                self.save_snapshot(id, std::sync::Arc::new(snapshot));
            }
            self.hand_over_curation(id);
        }
    }
    fn dispatch_events(&mut self, receive: &mut impl FnMut(&mut Self, CoreEvent)) {
        while let Some(effect) = self.events.pop() {
            match effect {
                Effect::Core(event) => {
                    if matches!(event, CoreEvent::SettingsChanged) {
                        self.telemetry.follow(&self.settings);
                    }
                    receive(self, event);
                }
                Effect::Account(event) => {
                    if event == AccountEvent::Synced {
                        self.dials.retain(|_, dial| {
                            matches!(dial, Dial::Opening { .. } | Dial::Held(_) | Dial::Removed)
                        });
                    }
                    self.reconcile();
                    receive(self, CoreEvent::Account(event));
                }
                Effect::Mcp(event) => receive(
                    self,
                    match event {
                        McpEvent::Changed => CoreEvent::McpSignInChanged,
                        McpEvent::OpenUrl(url) => CoreEvent::OpenUrl(url),
                    },
                ),
                Effect::Host(id, instance, event) => {
                    if self
                        .host_any(&id)
                        .is_none_or(|host| host.instance() != instance)
                    {
                        continue;
                    }
                    if let HostEvent::WslDistro { distro } = &event
                        && self.hosts_file.hosts.iter().any(|config| config.id == id)
                    {
                        let saved = self.files.update_hosts(|file| {
                            if let Some(config) =
                                file.hosts.iter_mut().find(|config| config.id == id)
                            {
                                config.kind = HostKind::Wsl {
                                    distro: distro.clone(),
                                };
                            }
                        });
                        match saved {
                            Ok(file) => self.hosts_file = file,
                            Err(error) => tracing::warn!(
                                host = %id,
                                error = %::diagnostics::chain(&error),
                                "couldn't save the host's WSL distribution"
                            ),
                        }
                    }
                    if let HostEvent::ThreadChanged {
                        thread_id,
                        change: ThreadChange::Presence | ThreadChange::Archived,
                    } = &event
                    {
                        self.check_cached_thread(&id, thread_id);
                    }
                    if let HostEvent::EditorCall { id: call_id, call } = &event {
                        self.editor_call(&id, call_id.clone(), call.clone());
                    }
                    if matches!(event, HostEvent::Changed(_))
                        && let Some(host) = self.hosts.get_mut(&id)
                    {
                        let live = host.is_live();
                        let removed = host.removed_from_account();
                        if live != host.reported_live {
                            host.reported_live = live;
                            self.events.push(CoreEvent::HostsChanged);
                        }
                        if removed {
                            self.account.check_machines();
                        }
                    }
                    receive(self, CoreEvent::Host { host: id, event });
                }
            }
        }
    }
    pub fn drain(&mut self) -> Vec<CoreEvent> {
        let mut events = Vec::new();
        self.drain_with(|_, event| events.push(event));
        events
    }
}
#[cfg(target_os = "ios")]
use aqua::platform::device::name as device_name;

#[cfg(not(target_os = "ios"))]
fn device_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .into_iter()
        .find_map(device_name_variable)
        .or_else(device_name_system)
        .unwrap_or_else(|| "Artisan Editor".to_owned())
}

#[cfg(not(target_os = "ios"))]
fn device_name_variable(key: &'static str) -> Option<String> {
    match std::env::var(key) {
        Ok(name) => Some(name).filter(|name| !name.trim().is_empty()),
        Err(std::env::VarError::NotPresent) => None,
        Err(error @ std::env::VarError::NotUnicode(_)) => {
            tracing::warn!(key, %error, "read the device name from the environment");
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn device_name_system() -> Option<String> {
    let asked = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .stdin(std::process::Stdio::null())
        .output();
    match asked {
        Ok(answer) if answer.status.success() => {
            let name = String::from_utf8_lossy(&answer.stdout).trim().to_owned();
            Some(name).filter(|name| !name.is_empty())
        }
        Ok(answer) => {
            tracing::warn!(status = %answer.status, "macOS didn't give the computer's name");
            None
        }
        Err(error) => {
            tracing::warn!(%error, "ask macOS for the computer's name");
            None
        }
    }
}

#[cfg(not(any(target_os = "ios", target_os = "macos")))]
fn device_name_system() -> Option<String> {
    match std::fs::read_to_string("/etc/hostname") {
        Ok(name) => Some(name.trim().to_owned()).filter(|name| !name.is_empty()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(%error, "read the device name from /etc/hostname");
            None
        }
    }
}

enum Source {
    Account,
    Mcp,
    Opened,
    Saved,
    Host(HostId),
}

#[cfg(not(target_arch = "wasm32"))]
struct Pairing {
    identities: Option<Identities>,
    ae: crate::core::ae::Ae,
    device_name: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl Pairing {
    async fn open(
        self,
        host: HostId,
        label: String,
    ) -> Result<(HostConfig, ForgeClient), DialError> {
        let identities = self
            .identities
            .ok_or_else(|| DialError::NoIdentity { host: host.clone() })?;
        let config =
            hosts::pair_this_machine(&self.ae, &identities, &self.device_name, host, label)
                .await
                .map_err(DialError::Pair)?;
        connected(config, &identities)
    }

    fn reopen(self, saved: HostConfig) -> Result<(HostConfig, ForgeClient), DialError> {
        let identities = self.identities.ok_or_else(|| DialError::NoIdentity {
            host: saved.id.clone(),
        })?;
        connected(saved, &identities)
    }

    async fn move_to_ml_dsa(
        self,
        files: EditorFiles,
        saved: HostConfig,
    ) -> Result<(), MoveCertificateError> {
        let host = || saved.id.clone();
        let identities = self
            .identities
            .ok_or_else(|| MoveCertificateError::NoIdentity { host: host() })?;
        let moved = hosts::move_to_ml_dsa(&self.ae, &identities, &self.device_name, &saved)
            .await
            .map_err(MoveCertificateError::Pair)?;
        let classical = saved.fingerprint.clone();
        runtime()
            .spawn_blocking(move || {
                files.update_hosts(|file| {
                    for known in &mut file.hosts {
                        if known.id == moved.id && known.fingerprint == classical {
                            known.fingerprint = moved.fingerprint.clone();
                            known.address.clone_from(&moved.address);
                        }
                    }
                })
            })
            .await
            .map_err(|source| MoveCertificateError::Task {
                host: host(),
                source,
            })?
            .map(|_saved| ())
            .map_err(|source| MoveCertificateError::Save {
                host: host(),
                source,
            })
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, thiserror::Error)]
enum MoveCertificateError {
    #[error("this device has no identity to pair with {host}")]
    NoIdentity { host: HostId },
    #[error("pair with this machine's Forge")]
    Pair(#[source] hosts::PairThisMachineError),
    #[error("save the new pairing with {host}")]
    Save {
        host: HostId,
        #[source]
        source: UpdateConfigError,
    },
    #[error("the task that saves the new pairing with {host} stopped")]
    Task {
        host: HostId,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("retire this device's P-256 certificate at {host}")]
    Retire {
        host: HostId,
        #[source]
        source: crate::core::client::CallError,
    },
}

#[cfg(not(target_arch = "wasm32"))]
fn connected(
    config: HostConfig,
    identities: &Identities,
) -> Result<(HostConfig, ForgeClient), DialError> {
    let client = hosts::client_of(&config, identities).map_err(|source| DialError::Client {
        host: config.id.clone(),
        source,
    })?;
    Ok((config, client))
}

async fn open_through_relay(
    id: HostId,
    machine: artisan_account::network::MachineEntry,
    account_id: String,
    session: Option<artisan_account::network::SessionToken>,
    route: services::RelayRoute,
    http: artisan_account::network::CoreSessionClient,
) -> Result<(HostConfig, ForgeClient), DialError> {
    let label = machine.label.clone();
    let config = HostConfig {
        id: id.clone(),
        name: label.clone(),
        address: String::new(),
        fingerprint: String::new().into(),
        kind: HostKind::Account {
            account: account_id.clone(),
            machine: machine.id.clone(),
        },
    };
    match session {
        None => Err(DialError::SignedOut {
            host: id.clone(),
            label,
        }),
        Some(session) => services::open_relay(route, http, session, account_id, machine)
            .await
            .map(|client| (config, client))
            .map_err(|source| DialError::Relay {
                host: id,
                label,
                source: Box::new(source),
            }),
    }
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("hosts", &self.hosts.len())
            .field("workspace_host", &self.workspace_host)
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "../../tests/core/store/device_name.rs"]
mod device_name_tests;
