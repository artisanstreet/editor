#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod approval;
mod enrollment;
mod fleet;
mod local;
use local::LocalAccount;
pub mod failure;
pub mod management;
pub mod passkeys;
mod phone;
mod push;
mod rename;
pub use push::PushSession;
pub(crate) mod watch;
use artisan_account::network::settings::Outcome;
use management::Management;
use passkeys::{AddPasskeyError, PasskeySignInError};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod vault;

use crate::core::{
    access::{self, EntryGate},
    config_file,
    delivery::{AdmissionOrder, Delivery},
    hosts::EditorFiles,
    runtime::runtime,
    services::Services,
};
pub use artisan_account::browser::Provider;
use artisan_account::browser::{self, Callback, Handoff, Problem, ReceiveError};
use artisan_account::network::{
    AccountProfile, CoreSessionClient, FinalizeProof, MachineEntry, MagicStatus, NetworkError,
    PhoneSignInResponse, RelayQuota, SecondStep, SessionToken,
};
pub use enrollment::LocalForge;
use enrollment::{AeBinding, BindForgeError};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, num::NonZeroUsize, time::Duration};

#[cfg(not(target_arch = "wasm32"))]
const CORE_URL_OVERRIDE: &str = "AST_CORE_BASE_URL";
const BROWSER_TIMEOUT: Duration = Duration::from_mins(10);
pub const HAS_LOCAL_FORGE: bool = !cfg!(any(target_arch = "wasm32", target_os = "ios"));
pub use artisan_account::AUTH_ORIGIN;

#[must_use]
pub fn sign_in_destination(auth_origin: &str, page: &url::Url) -> String {
    let mut back = page.clone();
    let mut kept = page
        .query_pairs()
        .filter(|(key, _)| key != "oauth")
        .peekable();
    back.set_fragment(None);
    back.set_query(None);
    if kept.peek().is_some() {
        back.query_pairs_mut().extend_pairs(kept);
    }
    let mut destination = url::Url::parse(auth_origin)
        .expect("invariant: the Editor's sign-in origin is a valid URL");
    destination
        .query_pairs_mut()
        .append_pair("return_to", back.as_str());
    destination.into()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountLink {
    Terms,
    Privacy,
}

impl AccountLink {
    #[must_use]
    pub fn url(self) -> String {
        let path = match self {
            Self::Terms => "/terms",
            Self::Privacy => "/privacy",
        };
        format!("https://artisan.st{path}")
    }
}
use crate::core::runtime::AbortOnDropHandle;

pub type AccountMachine = MachineEntry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEnd {
    Expired,
    AccountGone,
}

impl SessionEnd {
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::Expired => "You were signed out. Sign in again.",
            Self::AccountGone => "This account is no longer available.",
        }
    }

    pub(super) fn of(error: &NetworkError) -> Option<Self> {
        match error.core_code() {
            Some("unauthorized") => Some(Self::Expired),
            Some("gone") => Some(Self::AccountGone),
            Some(_) | None => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserSignIn {
    Provider(Provider),
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    ExistingSession,
}

#[derive(Clone, PartialEq, Eq)]
pub enum AccountPhase {
    SignedOut {
        ended: Option<SessionEnd>,
    },
    Restoring,
    Requesting,
    Browser {
        provider: Provider,
    },
    DeviceApproval {
        code: String,
    },
    Passkey,
    Pending {
        request_id: String,
        request_secret: String,
        email: String,
        expires_at: String,
    },
    EmailApproved {
        approval: Approval,
        rejected: Option<Factor>,
    },
    Finalizing {
        approval: Approval,
        factor: Option<SecondFactor>,
    },
    Authenticated {
        profile: AccountProfile,
        verified: bool,
    },
    Error {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub request_id: String,
    pub request_secret: String,
    pub email: String,
    pub challenge: Challenge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneWait {
    Asking,
    Showing {
        label: String,
        code: String,
        authenticator: bool,
    },
    Declined,
    Expired,
    Unreachable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Challenge {
    None,
    Authenticator,
    Phone(PhoneWait),
}

impl Challenge {
    const fn of(step: SecondStep) -> Self {
        match step {
            SecondStep::None => Self::None,
            SecondStep::Authenticator => Self::Authenticator,
            SecondStep::Phone => Self::Phone(PhoneWait::Asking),
        }
    }

    #[must_use]
    pub const fn needs_code(&self) -> bool {
        match self {
            Self::None => false,
            Self::Authenticator | Self::Phone(_) => true,
        }
    }

    #[must_use]
    pub fn instruction(&self) -> String {
        match self {
            Self::None => "Finish signing in on this device.".to_owned(),
            Self::Authenticator => {
                "Enter the 6-digit code from your authenticator app, or a recovery code.".to_owned()
            }
            Self::Phone(PhoneWait::Asking) => {
                "Asking your phone to approve this sign-in. You can also enter a recovery code."
                    .to_owned()
            }
            Self::Phone(PhoneWait::Showing {
                label,
                code,
                authenticator,
            }) => format!(
                "Open Artisan Passwords on {label} and approve the sign-in that shows {code}. You can also enter {}.",
                if *authenticator {
                    "a 6-digit code from your authenticator app, or a recovery code"
                } else {
                    "a recovery code, which turns off phone approval"
                }
            ),
            Self::Phone(PhoneWait::Declined) => {
                "The sign-in was declined on your phone. Start again, or enter a recovery code."
                    .to_owned()
            }
            Self::Phone(PhoneWait::Expired) => {
                "The request to your phone expired. Start again, or enter a recovery code."
                    .to_owned()
            }
            Self::Phone(PhoneWait::Unreachable) => {
                "Couldn't ask your phone yet. Trying again. You can also enter a recovery code."
                    .to_owned()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Factor {
    Authenticator,
    Recovery,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecondFactor {
    Authenticator(String),
    Recovery(String),
    Phone(String),
}

impl SecondFactor {
    #[must_use]
    pub fn parse(input: &str) -> Option<Self> {
        let code = input.trim();
        match (
            code.is_empty(),
            code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()),
        ) {
            (true, _) => None,
            (false, true) => Some(Self::Authenticator(code.to_owned())),
            (false, false) => Some(Self::Recovery(code.to_owned())),
        }
    }

    fn proof(&self) -> FinalizeProof {
        match self {
            Self::Authenticator(code) => FinalizeProof::Authenticator(code.clone()),
            Self::Recovery(code) => FinalizeProof::Recovery(code.clone()),
            Self::Phone(approval) => FinalizeProof::Phone(approval.clone()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum StartBrowserSignInError {
    #[error("make the browser hand-off secrets")]
    Handoff(#[source] getrandom::Error),
    #[error("listen for the browser's redirect")]
    Listen(#[source] std::io::Error),
}

#[derive(Debug, thiserror::Error)]
enum AccountRequestError {
    #[error("remove the Forge")]
    RemoveForge(#[source] NetworkError),
    #[error("sign out everywhere")]
    SignOutEverywhere(#[source] NetworkError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountEvent {
    Changed,
    Synced,
}

const fn relay_on_by_default() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct AccountFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local: Option<LocalAccount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_url: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(default, skip_serializing)]
    session_token: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(default)]
    in_keychain: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<AccountProfile>,
    #[serde(default = "relay_on_by_default")]
    relay_enabled: bool,
    #[serde(flatten)]
    pins: MachinePins,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct MachinePins {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    machine_keys: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    machine_ml_dsa_keys: BTreeMap<String, String>,
}

#[derive(Debug, thiserror::Error)]
#[error("machine {machine} presented key {presented}, not the key {pinned} this Editor first saw")]
pub(crate) struct MachineKeyChanged {
    machine: String,
    pinned: String,
    presented: String,
}

impl Default for AccountFile {
    fn default() -> Self {
        Self {
            local: None,
            base_url: None,
            #[cfg(not(target_arch = "wasm32"))]
            session_token: None,
            #[cfg(not(target_arch = "wasm32"))]
            in_keychain: false,
            profile: None,
            relay_enabled: true,
            pins: MachinePins::default(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum RestoreError {
    #[error("read the Editor account")]
    Account(#[from] config_file::ReadConfigError),
    #[cfg(not(target_arch = "wasm32"))]
    #[error("restore the Editor session")]
    Session(#[from] vault::SessionError),
}

enum SignInStatus {
    Waiting,
    Approved { email: String, step: SecondStep },
    Expired,
}

enum Message {
    Fleet(
        u64,
        Option<artisan_account::network::fleet::Update>,
        Result<artisan_account::network::fleet::Fleet, artisan_account::network::fleet::FleetError>,
    ),
    Requested(
        u64,
        String,
        Result<(String, String, String), NetworkError>,
        tokio::sync::oneshot::Sender<()>,
    ),
    PollFailed(u64, artisan_runtime::DeadlineError),
    Status(
        u64,
        String,
        String,
        Result<SignInStatus, NetworkError>,
        tokio::sync::oneshot::Sender<()>,
    ),
    Phone(
        u64,
        Result<PhoneSignInResponse, NetworkError>,
        tokio::sync::oneshot::Sender<()>,
    ),
    Finalized(u64, Result<SessionToken, NetworkError>),
    BrowserFailed(u64, BrowserFailure),
    PasskeyFailed(u64, PasskeySignInError),
    PasskeyAdded(u64, failure::Attempt, Result<(), AddPasskeyError>),
    Synced(
        u64,
        Result<AccountProfile, NetworkError>,
        Option<RelayQuota>,
        tokio::sync::oneshot::Sender<()>,
    ),
    Binding(u64, Result<AeBinding, BindForgeError>, bool),
    Request(u64, Result<(), NetworkError>, bool),
    Renamed(u64, String, Result<String, NetworkError>),
    Managed(u64, failure::Attempt, Result<Outcome, NetworkError>),
    MachinesChanged(u64),
}

pub(crate) struct AccountEvents {
    applied: Option<tokio::sync::oneshot::Sender<()>>,
}
impl Drop for AccountEvents {
    fn drop(&mut self) {
        if let Some(applied) = self.applied.take()
            && applied.send(()).is_err()
        {
            tracing::debug!("the account task stopped waiting for its transition to apply");
        }
    }
}

pub struct Account {
    local: Option<LocalAccount>,
    replica: fleet::Replica,
    files: EditorFiles,
    services: Services,
    http: CoreSessionClient,
    base_url: String,
    phase: AccountPhase,
    session: Option<SessionToken>,
    pub(crate) network: crate::core::store::Network,
    watch: watch::MachineWatch,
    binding: Option<AeBinding>,
    last_error: Option<crate::core::Problem>,
    relay_enabled: bool,
    relay_quota: Option<RelayQuota>,
    pins: MachinePins,
    delivery: Delivery<Message>,
    sign_in: Option<AbortOnDropHandle<()>>,
    sync: Option<AbortOnDropHandle<()>>,
    #[cfg(target_arch = "wasm32")]
    browser_session_pending: bool,
    forge: Option<AbortOnDropHandle<()>>,
    request: Option<AbortOnDropHandle<()>>,
    sign_generation: u64,
    sync_generation: u64,
    forge_generation: u64,
    request_generation: u64,
    renames: rename::Renames,
    management: Management,
    events: crate::core::store::Effects,
}

#[cfg(not(target_arch = "wasm32"))]
fn core_url_override() -> Option<String> {
    match std::env::var(CORE_URL_OVERRIDE) {
        Ok(url) => Some(url),
        Err(std::env::VarError::NotPresent) => None,
        Err(error @ std::env::VarError::NotUnicode(_)) => {
            tracing::warn!(%error, "read {CORE_URL_OVERRIDE}; using the saved or default Core URL");
            None
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn location_part(
    part: &str,
    read: impl FnOnce(&web_sys::Location) -> Result<String, wasm_bindgen::JsValue>,
) -> Option<String> {
    let location = web_sys::window()?.location();
    match read(&location) {
        Ok(value) => Some(value),
        Err(refusal) => {
            tracing::warn!(
                part,
                ?refusal,
                "the browser refused to read the page location"
            );
            None
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn loopback_origin() -> Option<String> {
    (location_part("hostname", web_sys::Location::hostname)? == "127.0.0.1")
        .then(|| location_part("origin", web_sys::Location::origin))
        .flatten()
}

#[cfg(target_arch = "wasm32")]
fn redirect_problem() -> Option<String> {
    match location_part("search", web_sys::Location::search)?.as_str() {
        "?oauth=cancelled" => Some("Sign-in was cancelled. You can try again.".to_owned()),
        "?oauth=failed" => Some("Couldn't finish sign-in. Try again.".to_owned()),
        _ => None,
    }
}

impl AccountFile {
    fn load(files: &EditorFiles) -> (Self, Option<RestoreError>) {
        match config_file::read(&files.dir.join("account.json")) {
            Ok(stored) => (stored, None),
            Err(error) => (Self::default(), Some(RestoreError::Account(error))),
        }
    }
}

impl Account {
    pub(crate) fn new(
        files: EditorFiles,
        services: Services,
        wake: aqua::mailbox::Sender<()>,
        order: AdmissionOrder,
        effects: crate::core::store::Effects,
    ) -> Self {
        let (stored, unreadable) = AccountFile::load(&files);
        #[cfg(not(target_arch = "wasm32"))]
        let configured = services
            .core_url
            .clone()
            .or_else(|| stored.base_url.clone())
            .or_else(core_url_override);
        #[cfg(target_arch = "wasm32")]
        let configured = services
            .core_url
            .clone()
            .or_else(loopback_origin)
            .or(stored.base_url);
        let base_url = configured
            .filter(|url| !url.trim().is_empty())
            .unwrap_or_else(|| "https://api.artisan.st".to_owned());
        let http = CoreSessionClient::new(&base_url).expect(
            "invariant: a rustls client with fixed settings and bundled roots always builds",
        );
        #[cfg(not(target_arch = "wasm32"))]
        let (stored, session, unreadable) = if stored.local.is_some_and(LocalAccount::standalone) {
            (stored, None, unreadable)
        } else {
            let mut stored = stored;
            match services.vault.restore(&files.dir, &base_url, &mut stored) {
                Ok(session) => (stored, session, unreadable),
                Err(error) => (stored, None, Some(RestoreError::Session(error))),
            }
        };
        #[cfg(target_arch = "wasm32")]
        let session = Some(SessionToken::browser_cookie());
        let phase = match (unreadable, &session, stored.profile) {
            (Some(error), _, _) => {
                tracing::warn!(
                    error = %::diagnostics::chain(&error),
                    "couldn't read the saved sign-in"
                );
                AccountPhase::Error {
                    message: "Couldn't read the sign-in saved on this device. Sign in again."
                        .to_owned(),
                }
            }
            (None, Some(_), Some(profile)) => AccountPhase::Authenticated {
                profile,
                verified: false,
            },
            #[cfg(not(target_arch = "wasm32"))]
            (None, Some(_), None) => AccountPhase::Restoring,
            #[cfg(target_arch = "wasm32")]
            (None, Some(_), None) => AccountPhase::SignedOut { ended: None },
            (None, None, _) => AccountPhase::SignedOut { ended: None },
        };
        #[cfg(target_arch = "wasm32")]
        let phase = redirect_problem().map_or(phase, |message| AccountPhase::Error { message });
        #[cfg(target_arch = "wasm32")]
        let browser_session_pending = !matches!(phase, AccountPhase::Error { .. });
        let mut this = Self {
            local: stored.local,
            replica: fleet::Replica::default(),
            files,
            services,
            http,
            base_url,
            phase,
            session,
            network: crate::core::store::Network::Online(0),
            watch: watch::MachineWatch::default(),
            binding: None,
            last_error: None,
            relay_enabled: stored.relay_enabled,
            relay_quota: None,
            pins: stored.pins,
            delivery: Delivery::with_order(
                NonZeroUsize::new(64)
                    .expect("invariant: the account delivery capacity is non-zero"),
                wake,
                order,
            ),
            sign_in: None,
            sync: None,
            #[cfg(target_arch = "wasm32")]
            browser_session_pending,
            forge: None,
            request: None,
            sign_generation: 0,
            sync_generation: 0,
            forge_generation: 0,
            request_generation: 0,
            renames: rename::Renames::default(),
            management: Management::default(),
            events: effects,
        };
        if this.profile().is_some() {
            this.reset_fleet();
            this.refresh_local_forge();
        }
        if !matches!(this.phase, AccountPhase::Error { .. }) {
            this.refresh();
        }
        this
    }

    pub fn phase(&self) -> &AccountPhase {
        &self.phase
    }

    #[cfg(target_arch = "wasm32")]
    pub fn browser_session_pending(&self) -> bool {
        self.browser_session_pending
    }
    pub fn profile(&self) -> Option<&AccountProfile> {
        match &self.phase {
            AccountPhase::Authenticated { profile, .. } => Some(profile),
            AccountPhase::SignedOut { .. }
            | AccountPhase::Restoring
            | AccountPhase::Requesting
            | AccountPhase::Browser { .. }
            | AccountPhase::DeviceApproval { .. }
            | AccountPhase::Passkey
            | AccountPhase::Pending { .. }
            | AccountPhase::EmailApproved { .. }
            | AccountPhase::Finalizing { .. }
            | AccountPhase::Error { .. } => None,
        }
    }
    pub fn machines(&self) -> Vec<AccountMachine> {
        self.profile()
            .map_or_default(|profile| access::live_machines(profile).cloned().collect())
    }
    pub(crate) fn entry_gate(&self) -> EntryGate {
        if self.is_local() {
            EntryGate::Local
        } else {
            access::entry_gate(&self.phase)
        }
    }
    pub const fn last_error(&self) -> Option<&crate::core::Problem> {
        self.last_error.as_ref()
    }
    pub fn local_forge(&self) -> LocalForge {
        match (&self.binding, self.profile()) {
            (Some(binding), Some(profile)) => enrollment::local_forge(binding, profile),
            _ => LocalForge::Unknown,
        }
    }
    pub fn reading_local_forge(&self) -> bool {
        self.binding.is_none() && self.forge.is_some()
    }
    pub(crate) fn session(&self) -> Option<SessionToken> {
        self.session.clone()
    }
    pub(crate) fn http(&self) -> &CoreSessionClient {
        &self.http
    }
    pub(crate) fn services(&self) -> &Services {
        &self.services
    }
    fn changed(&self) {
        self.events.account(AccountEvent::Changed);
    }
    #[must_use]
    pub fn relay_enabled(&self) -> bool {
        self.relay_enabled
    }
    pub fn set_relay_enabled(&mut self, enabled: bool) {
        if self.relay_enabled == enabled {
            return;
        }
        self.relay_enabled = enabled;
        if let Err(error) = self.persist() {
            self.last_error = Some(crate::core::Problem::caused_by(
                "Couldn't save your Relay preference on this device.",
                &error,
            ));
        }
        self.changed();
    }
    #[must_use]
    pub fn relay_quota(&self) -> Option<&RelayQuota> {
        self.relay_quota.as_ref()
    }
    pub(crate) fn trusts_machine_keys(&self, machine: &MachineEntry) -> bool {
        self.check_machine_keys(machine).is_ok()
    }

    fn check_machine_keys(&self, machine: &MachineEntry) -> Result<(), MachineKeyChanged> {
        let changed = |pinned: &str, presented: &str| MachineKeyChanged {
            machine: machine.id.clone(),
            pinned: pinned.to_owned(),
            presented: presented.to_owned(),
        };
        let ed25519 = machine.public_key.x.as_str();
        if let Some(pinned) = self.pins.machine_keys.get(&machine.id)
            && pinned != ed25519
        {
            return Err(changed(pinned, ed25519));
        }
        match (
            self.pins.machine_ml_dsa_keys.get(&machine.id),
            machine.ml_dsa_key.as_deref(),
        ) {
            (Some(pinned), Some(presented)) if pinned == presented => Ok(()),
            (Some(pinned), Some(presented)) => Err(changed(pinned, presented)),
            (Some(pinned), None) => Err(changed(pinned, "without an ML-DSA-65 key")),
            (None, Some(_) | None) => Ok(()),
        }
    }

    pub(crate) fn pin_machine_keys(
        &mut self,
        machine: &MachineEntry,
    ) -> Result<(), MachineKeyChanged> {
        self.check_machine_keys(machine)?;
        let new_ed25519 = !self.pins.machine_keys.contains_key(&machine.id);
        if new_ed25519 {
            self.pins
                .machine_keys
                .insert(machine.id.clone(), machine.public_key.x.clone());
        }
        let new_ml_dsa = match &machine.ml_dsa_key {
            Some(key) if !self.pins.machine_ml_dsa_keys.contains_key(&machine.id) => {
                self.pins
                    .machine_ml_dsa_keys
                    .insert(machine.id.clone(), key.clone());
                true
            }
            Some(_) | None => false,
        };
        if (new_ed25519 || new_ml_dsa)
            && let Err(error) = self.persist()
        {
            self.report("Couldn't save this computer's key on this device.", &error);
        }
        Ok(())
    }
    fn persist(&self) -> Result<(), config_file::WriteConfigError> {
        config_file::write(
            &self.files.dir.join("account.json"),
            &AccountFile {
                local: self.local,
                base_url: Some(self.base_url.clone()),
                #[cfg(not(target_arch = "wasm32"))]
                session_token: None,
                #[cfg(not(target_arch = "wasm32"))]
                in_keychain: self.session.is_some(),
                profile: self.profile().cloned(),
                relay_enabled: self.relay_enabled,
                pins: self.pins.clone(),
            },
        )
    }
    pub(crate) fn report(&mut self, headline: &str, error: &dyn std::error::Error) {
        let problem = crate::core::Problem::caused_by(headline, error);
        tracing::warn!(error = ?problem.detail(), "account step failed");
        self.last_error = Some(problem);
        self.changed();
    }
    fn persist_session(&mut self) {
        if let Err(error) = self.persist() {
            self.last_error = Some(crate::core::Problem::caused_by(
                "Couldn't save your sign-in on this device.",
                &error,
            ));
        }
    }

    fn clear_session(&mut self, ended: Option<SessionEnd>) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.session.is_some()
            && let Err(error) = self.services.vault.delete(&self.files.dir, &self.base_url)
        {
            self.report("Couldn't remove the saved sign-in on this device.", &error);
        }
        self.management.forget();
        self.session = None;
        if let Some(LocalAccount::Upgrading { marketplace }) = self.local {
            self.local = match self.binding {
                Some(AeBinding::Enrolled { .. }) => None,
                None
                | Some(AeBinding::Unenrolled | AeBinding::Pending | AeBinding::Claimed { .. }) => {
                    Some(LocalAccount::Active { marketplace })
                }
            };
        }
        self.binding = None;
        self.phase = AccountPhase::SignedOut { ended };
        self.reset_fleet();
        self.stop_watching_machines();
        self.relay_quota = None;
        self.sign_in = None;
        self.sync = None;
        #[cfg(target_arch = "wasm32")]
        {
            self.browser_session_pending = false;
        }
        self.forge = None;
        self.request = None;
        self.renames.clear();
        self.sign_generation += 1;
        self.sync_generation += 1;
        self.forge_generation += 1;
        self.request_generation += 1;
        self.persist_session();
        self.changed();
    }
    fn fail_sign_in(&mut self, error: &NetworkError) {
        self.reject_sign_in(failure::sign_in_failure(error).to_owned());
    }
    fn reject_sign_in(&mut self, message: String) {
        self.sign_in = None;
        self.phase = AccountPhase::Error { message };
        self.changed();
    }
    pub fn request_link(&mut self, email: &str, device_name: String) {
        self.sign_generation += 1;
        let generation = self.sign_generation;
        let http = self.http.clone();
        let email = email.trim().to_owned();
        let sender = self.delivery.sender();
        self.phase = AccountPhase::Requesting;
        self.last_error = None;
        self.changed();
        self.sign_in = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let result = http
                .magic_request(&email, &device_name)
                .await
                .map(|response| {
                    (
                        response.request_id,
                        response.request_secret,
                        response.expires_at,
                    )
                });
            let request = result
                .as_ref()
                .ok()
                .map(|(id, secret, _)| (id.clone(), secret.clone()));
            let (applied, acknowledged) = tokio::sync::oneshot::channel();
            if sender
                .send(Message::Requested(generation, email, result, applied))
                .await
                .is_err()
            {
                return;
            }
            let Some((id, secret)) = request else {
                return;
            };
            if acknowledged.await.is_err() {
                return;
            }
            loop {
                if let Err(error) = artisan_runtime::sleep(Duration::from_secs(3)).await {
                    sender.offer(Message::PollFailed(generation, error)).await;
                    return;
                }
                let result =
                    http.magic_status(&id, &secret)
                        .await
                        .map(|status| match status.status {
                            MagicStatus::Pending => SignInStatus::Waiting,
                            MagicStatus::EmailApproved => SignInStatus::Approved {
                                email: status.email,
                                step: status.second_step,
                            },
                            MagicStatus::Completed | MagicStatus::Expired => SignInStatus::Expired,
                        });
                let done = !matches!(&result, Ok(SignInStatus::Waiting))
                    && !result.as_ref().is_err_and(NetworkError::is_unreachable);
                let (applied, acknowledged) = tokio::sync::oneshot::channel();
                if sender
                    .send(Message::Status(
                        generation,
                        id.clone(),
                        secret.clone(),
                        result,
                        applied,
                    ))
                    .await
                    .is_err()
                {
                    return;
                }
                if done || acknowledged.await.is_err() {
                    return;
                }
            }
        })));
    }

    pub fn begin_browser_sign_in(
        &mut self,
        method: BrowserSignIn,
        auth_origin: &str,
    ) -> Option<String> {
        match method {
            BrowserSignIn::Provider(provider) => self.sign_in_with(provider, auth_origin),
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            BrowserSignIn::ExistingSession => self.sign_in_from_browser(auth_origin),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn sign_in_with(&mut self, provider: Provider, auth_origin: &str) -> Option<String> {
        let started = Handoff::generate()
            .map_err(StartBrowserSignInError::Handoff)
            .and_then(|handoff| {
                browser::bind()
                    .map(|bound| (handoff, bound))
                    .map_err(StartBrowserSignInError::Listen)
            });
        let (handoff, (listener, port)) = match started {
            Ok(started) => started,
            Err(error) => {
                tracing::warn!(
                    "couldn't start browser sign-in: {}",
                    ::diagnostics::chain(&error)
                );
                self.phase = AccountPhase::Error {
                    message: format!("Couldn't start {} sign-in. Try again.", provider.name()),
                };
                self.changed();
                return None;
            }
        };
        self.sign_generation += 1;
        let generation = self.sign_generation;
        let http = self.http.clone();
        let sender = self.delivery.sender();
        let origin = auth_origin.to_owned();
        let url = handoff.start_url(auth_origin, provider, port);
        self.phase = AccountPhase::Browser { provider };
        self.last_error = None;
        self.changed();
        self.sign_in = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let callback =
                browser::receive(listener, handoff.state(), &origin, BROWSER_TIMEOUT).await;
            let message = match callback {
                Ok(Callback::Code(code)) => Message::Finalized(
                    generation,
                    http.desktop_redeem(&code, handoff.verifier())
                        .await
                        .map(|(_, token)| token),
                ),
                Ok(Callback::Problem(problem)) => {
                    Message::BrowserFailed(generation, BrowserFailure::Problem(provider, problem))
                }
                Err(error) => {
                    Message::BrowserFailed(generation, BrowserFailure::Receive(provider, error))
                }
            };
            sender.offer(message).await;
        })));
        Some(url)
    }

    #[cfg(target_arch = "wasm32")]
    fn sign_in_with(&mut self, provider: Provider, auth_origin: &str) -> Option<String> {
        let provider = match provider {
            Provider::Google => "google",
            Provider::GitHub => "github",
        };
        if let Some(origin) = loopback_origin() {
            return Some(format!("{origin}/oauth/start/{provider}"));
        }
        let page = location_part("href", web_sys::Location::href)?;
        let page =
            url::Url::parse(&page).expect("invariant: the browser's page address is a valid URL");
        Some(sign_in_destination(auth_origin, &page))
    }

    pub fn finish_sign_in(&mut self, factor: Option<SecondFactor>) {
        let AccountPhase::EmailApproved { approval, .. } = &self.phase else {
            return;
        };
        let approval = approval.clone();
        let (id, secret) = (approval.request_id.clone(), approval.request_secret.clone());
        self.sign_generation += 1;
        let generation = self.sign_generation;
        let http = self.http.clone();
        let sender = self.delivery.sender();
        let proof = factor
            .as_ref()
            .map_or(FinalizeProof::None, SecondFactor::proof);
        self.phase = AccountPhase::Finalizing { approval, factor };
        self.changed();
        self.sign_in = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let result = http
                .magic_finalize(&id, &secret, proof)
                .await
                .map(|(_, token)| token);
            sender.offer(Message::Finalized(generation, result)).await;
        })));
    }
    pub fn clear_rejection(&mut self) {
        if let AccountPhase::EmailApproved { rejected, .. } = &mut self.phase
            && rejected.take().is_some()
        {
            self.changed();
        }
    }
    pub fn dismiss_error(&mut self) {
        self.sign_in = None;
        self.sign_generation += 1;
        self.phase = AccountPhase::SignedOut { ended: None };
        self.changed();
    }
    fn shared_relay(&self) -> Option<&artisan_account::relay_client::Fleet> {
        match &self.services.relay {
            crate::core::services::RelayRoute::Dial(route) => route.fleet().map(|(_, fleet)| fleet),
            crate::core::services::RelayRoute::Off => None,
        }
    }

    pub(crate) fn suspend_network(&mut self) {
        self.stop_watching_machines();
        self.stop_fleet();
        self.sync_generation += 1;
        self.sync = None;
        if let Some(fleet) = self.shared_relay() {
            fleet.suspend();
        }
    }

    pub(crate) fn resume_network(&mut self) {
        if let Some(fleet) = self.shared_relay() {
            fleet.resume();
        }
        self.refresh();
        if self.profile().is_some() {
            self.refresh_fleet();
        }
    }

    pub fn refresh(&mut self) {
        if !self.network.online() {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        self.sync_generation += 1;
        let generation = self.sync_generation;
        let http = self.http.clone();
        let sender = self.delivery.sender();
        self.sync = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let mut delay = Duration::from_secs(2);
            loop {
                let result = http.me(&session).await;
                let quota = match &result {
                    Ok(_) => match http.relay_quota(&session).await {
                        Ok(quota) => Some(quota),
                        Err(error) => {
                            tracing::warn!(
                                generation,
                                error = %::diagnostics::chain(&error),
                                "couldn't load the Relay quota"
                            );
                            None
                        }
                    },
                    Err(_) => None,
                };
                let retry = matches!(&result, Err(error) if SessionEnd::of(error).is_none());
                let (applied, acknowledged) = tokio::sync::oneshot::channel();
                if sender
                    .send(Message::Synced(generation, result, quota, applied))
                    .await
                    .is_err()
                {
                    return;
                }
                if !retry || acknowledged.await.is_err() {
                    return;
                }
                if let Err(error) = artisan_runtime::sleep(delay).await {
                    tracing::warn!(generation, %error, "couldn't schedule account refresh");
                    return;
                }
                delay = (delay * 2).min(Duration::from_secs(60));
            }
        })));
    }
    pub fn sign_out(&mut self) {
        if let Some(session) = self.session.clone() {
            let http = self.http.clone();
            runtime().spawn(async move {
                if let Err(error) = http.revoke_current(&session).await {
                    tracing::warn!(
                        "couldn't revoke the session at Core: {}",
                        ::diagnostics::chain(&error)
                    );
                }
            });
        }
        self.clear_session(None);
    }
    pub fn sign_out_everywhere(&mut self) {
        self.request_action(None);
    }
    pub fn remove_machine(&mut self, machine_id: String) {
        self.request_action(Some(machine_id));
    }
    fn request_action(&mut self, machine: Option<String>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.request_generation += 1;
        let generation = self.request_generation;
        let http = self.http.clone();
        let sender = self.delivery.sender();
        self.request = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let remove = machine.is_some();
            let result = match machine {
                Some(id) => http.revoke_machine(&session, &id).await,
                None => http.revoke_all_sessions(&session).await,
            };
            sender
                .offer(Message::Request(generation, result, remove))
                .await;
        })));
    }
    pub fn refresh_local_forge(&mut self) {
        if !HAS_LOCAL_FORGE {
            return;
        }
        self.forge_generation += 1;
        let generation = self.forge_generation;
        let (ae, core, sender) = (
            self.services.ae.clone(),
            self.base_url.clone(),
            self.delivery.sender(),
        );
        self.forge = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let result = enrollment::read_status(&ae, &core).await;
            sender
                .offer(Message::Binding(generation, result, false))
                .await;
        })));
    }
    pub fn enroll_named(&mut self, label: Option<String>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let replace = matches!(self.local_forge(), LocalForge::Revoked { .. });
        self.forge_generation += 1;
        let generation = self.forge_generation;
        let (ae, core_url, http, sender) = (
            self.services.ae.clone(),
            self.base_url.clone(),
            self.http.clone(),
            self.delivery.sender(),
        );
        self.last_error = None;
        self.forge = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let result = async {
                let mut args = vec!["account", "--core", &core_url, "enroll", "--json"];
                if let Some(label) = label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    args.extend(["--label", label]);
                }
                if replace {
                    args.push("--replace");
                }
                let printed = ae.run(&args).await.map_err(BindForgeError::Enroll)?;
                let enrollment: enrollment::Enrollment =
                    serde_json::from_str(&printed).map_err(BindForgeError::ReadEnrollment)?;
                let code = artisan_account::normalise_code(&enrollment.code);
                http.claim_enrollment(&session, &code)
                    .await
                    .map_err(BindForgeError::Claim)?;
                enrollment::read_status(&ae, &core_url).await
            }
            .await;
            sender
                .offer(Message::Binding(generation, result, false))
                .await;
        })));
    }
    pub fn confirm_forge(&mut self) {
        let Some(account_id) = self.profile().map(|profile| profile.account_id.clone()) else {
            return;
        };
        self.forge_generation += 1;
        let generation = self.forge_generation;
        let (ae, core, sender) = (
            self.services.ae.clone(),
            self.base_url.clone(),
            self.delivery.sender(),
        );
        self.last_error = None;
        self.forge = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let result = async {
                ae.run(&[
                    "account",
                    "--core",
                    &core,
                    "confirm",
                    "--yes",
                    "--account-id",
                    &account_id,
                ])
                .await
                .map_err(|source| BindForgeError::Confirm {
                    account: account_id.clone(),
                    source,
                })?;
                enrollment::read_status(&ae, &core).await
            }
            .await;
            sender
                .offer(Message::Binding(generation, result, true))
                .await;
        })));
    }
    pub(crate) fn peek_order(&mut self) -> Option<u64> {
        self.delivery.peek_order()
    }
    pub(crate) fn admitted(&self) -> usize {
        self.delivery.admitted()
    }
    pub(crate) fn drain(&mut self) -> AccountEvents {
        let applied = self
            .delivery
            .drain_one()
            .and_then(|message| self.apply(message));
        AccountEvents { applied }
    }
    fn apply(&mut self, message: Message) -> Option<tokio::sync::oneshot::Sender<()>> {
        match message {
            Message::Fleet(generation, sent, result) => {
                self.received_fleet(generation, sent, result);
                None
            }
            Message::Requested(generation, email, result, applied)
                if generation == self.sign_generation =>
            {
                self.requested(email, result);
                Some(applied)
            }
            Message::PollFailed(generation, error) if generation == self.sign_generation => {
                tracing::warn!(generation, %error, "couldn't schedule sign-in polling");
                self.reject_sign_in("Couldn't check your sign-in. Request a new link.".to_owned());
                None
            }
            Message::Status(generation, id, secret, result, applied)
                if generation == self.sign_generation =>
            {
                self.status(id, secret, result);
                Some(applied)
            }
            Message::Phone(generation, result, applied) if generation == self.sign_generation => {
                self.phone_answered(result);
                Some(applied)
            }
            Message::Finalized(generation, result) if generation == self.sign_generation => {
                self.finalized(result);
                None
            }
            Message::BrowserFailed(generation, failure) if generation == self.sign_generation => {
                self.reject_sign_in(failure.message());
                None
            }
            Message::PasskeyFailed(generation, error) if generation == self.sign_generation => {
                self.passkey_failed(&error);
                None
            }
            Message::PasskeyAdded(generation, attempt, result)
                if generation == self.management.generation =>
            {
                self.passkey_added(attempt, result);
                None
            }
            Message::Synced(generation, result, quota, applied)
                if generation == self.sync_generation =>
            {
                #[cfg(target_arch = "wasm32")]
                {
                    self.browser_session_pending = false;
                }
                if let Some(quota) = quota {
                    self.relay_quota = Some(quota);
                }
                self.synced(result);
                Some(applied)
            }
            Message::Binding(generation, result, refresh)
                if generation == self.forge_generation =>
            {
                self.bound(result, refresh);
                None
            }
            Message::Request(generation, result, remove)
                if generation == self.request_generation =>
            {
                self.request_finished(result, remove);
                None
            }
            Message::Managed(generation, attempt, result)
                if generation == self.management.generation =>
            {
                self.managed(attempt, result);
                None
            }
            Message::Renamed(generation, machine, result) => {
                self.renamed(generation, machine, result);
                None
            }
            Message::MachinesChanged(generation) => {
                self.machines_changed(generation);
                None
            }
            Message::Managed(..)
            | Message::Requested(..)
            | Message::PollFailed(..)
            | Message::Status(..)
            | Message::Phone(..)
            | Message::Finalized(..)
            | Message::BrowserFailed(..)
            | Message::PasskeyFailed(..)
            | Message::PasskeyAdded(..)
            | Message::Synced(..)
            | Message::Binding(..)
            | Message::Request(..) => None,
        }
    }
    fn requested(&mut self, email: String, result: Result<(String, String, String), NetworkError>) {
        match result {
            Ok((request_id, request_secret, expires_at)) => {
                self.phase = AccountPhase::Pending {
                    request_id,
                    request_secret,
                    email,
                    expires_at,
                };
                self.changed();
            }
            Err(error) => self.fail_sign_in(&error),
        }
    }
    fn status(&mut self, id: String, secret: String, result: Result<SignInStatus, NetworkError>) {
        match result {
            Err(error) if error.is_unreachable() => {}
            Err(error) => self.fail_sign_in(&error),
            Ok(SignInStatus::Waiting) => {}
            Ok(SignInStatus::Approved { email, step }) => {
                self.phase = AccountPhase::EmailApproved {
                    approval: Approval {
                        request_id: id,
                        request_secret: secret,
                        email,
                        challenge: Challenge::of(step),
                    },
                    rejected: None,
                };
                self.watch_phone();
                self.changed();
            }
            Ok(SignInStatus::Expired) => {
                self.phase = AccountPhase::Error {
                    message: "That sign-in request expired. Start again.".to_owned(),
                };
                self.changed();
            }
        }
    }
    fn finalized(&mut self, result: Result<SessionToken, NetworkError>) {
        match result {
            Ok(token) => {
                #[cfg(not(target_arch = "wasm32"))]
                if let Err(error) =
                    self.services
                        .vault
                        .save(&self.files.dir, &self.base_url, &token)
                {
                    self.phase = AccountPhase::Error {
                        message: "Couldn't save your sign-in on this device.".to_owned(),
                    };
                    self.report("Couldn't save your sign-in on this device.", &error);
                    return;
                }
                self.session = Some(token);
                self.phase = AccountPhase::Restoring;
                self.persist_session();
                self.changed();
                self.refresh();
            }
            Err(error) => match (&self.phase, &error) {
                (
                    AccountPhase::Finalizing {
                        approval,
                        factor: Some(factor),
                    },
                    NetworkError::Core { code, .. },
                ) if code == "forbidden" => {
                    let mut approval = approval.clone();
                    let rejected = match factor {
                        SecondFactor::Phone(_) => {
                            approval.challenge = Challenge::Phone(PhoneWait::Expired);
                            None
                        }
                        SecondFactor::Authenticator(_) => Some(Factor::Authenticator),
                        SecondFactor::Recovery(_) => Some(Factor::Recovery),
                    };
                    let asking = rejected.is_some();
                    self.phase = AccountPhase::EmailApproved { approval, rejected };
                    if asking {
                        self.watch_phone();
                    }
                    self.changed();
                }
                _ => self.fail_sign_in(&error),
            },
        }
    }
    fn synced(&mut self, result: Result<AccountProfile, NetworkError>) {
        match result {
            Ok(profile) => {
                let switched = self
                    .profile()
                    .is_none_or(|old| old.account_id != profile.account_id);
                self.phase = AccountPhase::Authenticated {
                    profile,
                    verified: true,
                };
                if switched {
                    self.management.forget();
                    self.reset_fleet();
                }
                self.persist_session();
                if self.binding.is_none() && self.forge.is_none() {
                    self.refresh_local_forge();
                }
                self.keep_watching_machines();
                self.events.account(AccountEvent::Synced);
                self.changed();
            }
            Err(error) if let Some(ended) = SessionEnd::of(&error) => {
                self.clear_session(Some(ended));
            }
            Err(error) => {
                tracing::warn!(?error, "Core unreachable; keeping the saved session");
                if let AccountPhase::Authenticated { verified, .. } = &mut self.phase {
                    *verified = false;
                }
                self.changed();
            }
        }
    }
    fn bound(&mut self, result: Result<AeBinding, BindForgeError>, refresh: bool) {
        self.forge = None;
        match result {
            Ok(binding) => {
                self.binding = Some(binding);
                self.changed();
                if refresh {
                    self.refresh();
                }
            }
            Err(error) => self.report("Couldn't connect this Forge to your account.", &error),
        }
    }
    fn request_finished(&mut self, result: Result<(), NetworkError>, remove: bool) {
        self.request = None;
        match result {
            Ok(()) if remove => self.refresh(),
            Ok(()) => self.clear_session(None),
            Err(error) if let Some(ended) = SessionEnd::of(&error) => {
                self.clear_session(Some(ended));
            }
            Err(source) if remove => self.report(
                "Couldn't remove this Forge from your account.",
                &AccountRequestError::RemoveForge(source),
            ),
            Err(source) => self.report(
                "Couldn't sign out everywhere.",
                &AccountRequestError::SignOutEverywhere(source),
            ),
        }
    }
}

#[derive(Debug)]
enum BrowserFailure {
    Problem(Provider, Problem),
    Receive(Provider, ReceiveError),
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    Approval(artisan_account::remote::ApprovalError),
}

impl BrowserFailure {
    fn message(&self) -> String {
        match self {
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            Self::Approval(error) => approval::message(error),
            Self::Problem(provider, problem) => problem.message(*provider),
            Self::Receive(provider, error) => {
                tracing::warn!(
                    provider = provider.name(),
                    "browser sign-in failed: {}",
                    ::diagnostics::chain(error)
                );
                match error {
                    ReceiveError::TimedOut { .. } => Problem::Unfinished.message(*provider),
                    ReceiveError::Listen(_) | ReceiveError::Accept(_) => format!(
                        "Couldn't receive the {} sign-in from your browser. Press the button to try again.",
                        provider.name()
                    ),
                }
            }
        }
    }
}

impl std::fmt::Debug for AccountPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::SignedOut { .. } => "SignedOut",
            Self::Restoring => "Restoring",
            Self::Requesting => "Requesting",
            Self::Browser { .. } => "Browser",
            Self::DeviceApproval { .. } => "DeviceApproval",
            Self::Passkey => "Passkey",
            Self::Pending { .. } => "Pending",
            Self::EmailApproved { .. } => "EmailApproved",
            Self::Finalizing { .. } => "Finalizing",
            Self::Authenticated { .. } => "Authenticated",
            Self::Error { .. } => "Error",
        };
        f.debug_struct(name).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("phase", &self.phase)
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}
