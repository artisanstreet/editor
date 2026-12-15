use artisan_vault as crypto;
mod protocol;
mod recovery;

pub use recovery::RecoveryError;

pub use crypto::CryptoError;
pub use protocol::PacketError;

use crate::core::{BuildCoreClientError, CoreCallError, CoreClient, core_base_url};
use crate::sync::{MachineIdentity, MachineIdentityError, load_machine_identity};
use artisan_api::{EngineId, InstallState, VaultAction};
use crypto::Identity;
use forge_engines::{EngineChange, Engines, InactiveVault, VaultAccessError, vault::Credential};
use protocol::{Action, Entry, Packet, Vault};
use serde::Deserialize;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Identity(#[from] MachineIdentityError),
    #[error("pair this computer with your Artisan account first")]
    Unenrolled,
    #[error("this computer belongs to a different Artisan account")]
    Account,
    #[error("invalid credential for {0}")]
    Invalid(EngineId),
    #[error(transparent)]
    Client(#[from] BuildCoreClientError),
    #[error("the Editor vault is unavailable (HTTP {status})")]
    Refused { status: reqwest::StatusCode },
    #[error(transparent)]
    Request(CoreCallError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Packet(#[from] PacketError),
    #[error(transparent)]
    Access(#[from] VaultAccessError),
    #[error("this computer is blocked in the Artisan Editor vault")]
    Blocked,
    #[error("unexpected Editor vault receipt")]
    Receipt,
    #[error("encode the Editor vault request")]
    Encode(#[from] serde_json::Error),
}

impl From<CoreCallError> for SyncError {
    fn from(error: CoreCallError) -> Self {
        match error {
            CoreCallError::Refused { status, .. } => Self::Refused { status },
            other @ (CoreCallError::Proof { .. }
            | CoreCallError::Encode { .. }
            | CoreCallError::Reach { .. }
            | CoreCallError::ReadRefusal { .. }
            | CoreCallError::Decode { .. }) => Self::Request(other),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Snapshot {
    Updated {
        vault: Arc<Vault>,
        stamp: String,
    },
    Current {
        unchanged: bool,
    },
    Blocked {
        #[serde(rename = "vault")]
        _vault: (),
    },
}

#[derive(Debug, Deserialize)]
struct Receipt {
    id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Empty,
    Waiting,
    Saved,
}

#[derive(Debug)]
pub struct Report {
    pub computers: usize,
    pub passwords: bool,
    pub recovery: bool,
    pub credentials: Vec<(EngineId, State)>,
}

#[derive(Debug)]
pub struct Client {
    core: CoreClient,
    machine: MachineIdentity,
    user: Box<Identity>,
    registration: serde_json::Value,
    snapshot: tokio::sync::Mutex<Option<(String, Arc<Vault>)>>,
}

impl Client {
    pub fn load(data: &Path) -> Result<Self, SyncError> {
        Self::new(load_machine_identity(data)?.ok_or(SyncError::Unenrolled)?)
    }

    fn new(machine: MachineIdentity) -> Result<Self, SyncError> {
        let core = CoreClient::new(&core_base_url(None))?;
        let user = Box::new(Identity::machine(
            &machine.account_id,
            &machine.machine_id,
            &machine.secret,
        )?);
        let binding =
            serde_json::to_vec(&(&machine.account_id, &machine.machine_id, &user.profile.id))?;
        let signature = user.sign("editor-device", &binding)?;
        let registration = serde_json::json!({ "profile": user.profile, "signature": signature });
        Ok(Self {
            core,
            machine,
            user,
            registration,
            snapshot: tokio::sync::Mutex::new(None),
        })
    }

    async fn read(&self) -> Result<Arc<Vault>, SyncError> {
        let mut previous = self.snapshot.lock().await;
        let check = previous
            .as_ref()
            .map(|(stamp, _)| serde_json::json!({ "id": self.user.profile.id, "stamp": stamp }));
        let snapshot: Snapshot = self
            .core
            .machine_post(
                "Editor vault sync",
                "/v1/editor-vault/sync",
                &self.machine.machine_id,
                &self.machine.secret,
                check.as_ref().unwrap_or(&self.registration),
            )
            .await?;
        match snapshot {
            Snapshot::Updated { vault, stamp } => {
                vault.verify(&self.user, &self.machine.machine_id)?;
                if let Some((_, prior)) = previous.as_ref() {
                    vault.verify_progress(prior)?;
                }
                *previous = Some((stamp, Arc::clone(&vault)));
                Ok(vault)
            }
            Snapshot::Current { unchanged: true } => previous
                .as_ref()
                .map(|(_, vault)| Arc::clone(vault))
                .ok_or(SyncError::Receipt),
            Snapshot::Current { unchanged: false } => Err(SyncError::Receipt),
            Snapshot::Blocked { .. } => {
                *previous = None;
                Err(SyncError::Blocked)
            }
        }
    }

    async fn write(&self, vault: &Vault, packet: &Packet) -> Result<(), SyncError> {
        let receipt: Receipt = self
            .core
            .machine_post(
                "Editor vault write",
                "/v1/editor-vault/write",
                &self.machine.machine_id,
                &self.machine.secret,
                &serde_json::to_value(packet)?,
            )
            .await?;
        if receipt.id != vault.id {
            return Err(SyncError::Receipt);
        }
        Ok(())
    }

    pub async fn save(&self, credential: &Credential) -> Result<(), SyncError> {
        let vault = self.read().await?;
        let packet = vault.revise(
            &self.user,
            credential.engine(),
            Action::Save,
            Some(credential),
        )?;
        self.write(&vault, &packet).await
    }

    pub async fn remove(&self, engine: EngineId) -> Result<(), SyncError> {
        let vault = self.read().await?;
        let packet = vault.revise(&self.user, engine, Action::Remove, None)?;
        self.write(&vault, &packet).await
    }

    pub async fn sync(&self, engines: &Engines) -> Result<Report, SyncError> {
        let _guard = engines.vault_sync_guard().await;
        self.synchronize(engines).await
    }

    async fn synchronize(&self, engines: &Engines) -> Result<Report, SyncError> {
        for attempt in 0..=2 {
            match self.apply(engines).await {
                Err(SyncError::Refused {
                    status: reqwest::StatusCode::CONFLICT,
                }) if attempt < 2 => {}
                Err(
                    error @ (SyncError::Blocked
                    | SyncError::Refused {
                        status: reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN,
                    }),
                ) => {
                    clear(engines, InactiveVault::Blocked);
                    return Err(error);
                }
                Err(
                    error @ (SyncError::Crypto(_) | SyncError::Packet(_) | SyncError::Access(_)),
                ) => {
                    clear(engines, InactiveVault::Unavailable);
                    return Err(error);
                }
                result => return result,
            }
        }
        unreachable!("the last sync attempt always returns")
    }

    async fn apply(&self, engines: &Engines) -> Result<Report, SyncError> {
        let vault = self.read().await?;
        let recipients = vault.recipients()?;
        let mut credentials = Vec::new();
        let mut grants = Vec::new();
        for engine in EngineId::ALL {
            let packet = vault.entry(engine);
            let state = match packet.map(|packet| packet.open(&self.user)).transpose()? {
                None | Some(Entry::Removed) => {
                    engines.clear_vault(engine, InactiveVault::Empty);
                    State::Empty
                }
                Some(Entry::Waiting) => {
                    engines.clear_vault(engine, InactiveVault::Waiting);
                    State::Waiting
                }
                Some(Entry::Ready(value)) => {
                    if packet.is_some_and(|packet| !packet.addressed(&recipients)) {
                        grants.push(vault.revise(
                            &self.user,
                            engine,
                            Action::Grant,
                            Some(&value),
                        )?);
                    }
                    engines.supply_vault(&vault.id, value).await?;
                    State::Saved
                }
            };
            credentials.push((engine, state));
        }
        for grant in grants {
            self.write(&vault, &grant).await?;
        }
        Ok(Report {
            computers: vault.devices.iter().filter(|device| device.enabled).count(),
            passwords: vault.owner.is_some(),
            recovery: vault.recovery.is_some(),
            credentials,
        })
    }
}

pub(crate) async fn change(
    data: &Path,
    engines: &Engines,
    engine: EngineId,
    account_id: &str,
    operation: VaultAction,
) -> Result<(), SyncError> {
    let _guard = engines.vault_sync_guard().await;
    let client = Client::load(data)?;
    if client.machine.account_id != account_id {
        return Err(SyncError::Account);
    }
    match operation {
        VaultAction::Save { key, setup_token } => {
            let credential =
                Credential::from_key(engine, key, setup_token).ok_or(SyncError::Invalid(engine))?;
            client.save(&credential).await?;
            engines.resume_vault(engine)?;
        }
        VaultAction::Remove => {
            client.remove(engine).await?;
            engines.clear_vault(engine, InactiveVault::Empty);
        }
        VaultAction::Resume => engines.resume_vault(engine)?,
        VaultAction::Pause => {
            engines.pause_vault(engine)?;
            return Ok(());
        }
    }
    client.synchronize(engines).await?;
    Ok(())
}

fn clear(engines: &Engines, state: InactiveVault) {
    for engine in EngineId::ALL {
        engines.clear_vault(engine, state);
    }
}

pub(crate) async fn run(
    data: std::path::PathBuf,
    identity: MachineIdentity,
    engines: Engines,
    shutdown: CancellationToken,
) {
    let client = match Client::new(identity) {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, "could not start Editor vault sync");
            return;
        }
    };
    let mut changes = engines.subscribe();
    let mut interval = tokio::time::interval(Duration::from_secs(30));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut installed = std::collections::BTreeSet::new();
    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            _ = interval.tick() => {}
            change = changes.recv() => match change {
                Ok(EngineChange::Full(status)) => {
                    if !matches!(status.install, InstallState::Installed { .. }) {
                        installed.remove(&status.engine);
                        continue;
                    }
                    if !installed.insert(status.engine) {
                        continue;
                    }
                }
                Ok(_) => continue,
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
        }
        match load_machine_identity(&data) {
            Ok(Some(current))
                if current.account_id == client.machine.account_id
                    && current.machine_id == client.machine.machine_id
                    && current.secret == client.machine.secret => {}
            Ok(_) => break,
            Err(error) => {
                tracing::warn!(%error, "could not confirm this computer's enrollment");
                clear(&engines, InactiveVault::Unavailable);
                continue;
            }
        }
        let result = tokio::select! {
            () = shutdown.cancelled() => break,
            result = client.sync(&engines) => result,
        };
        match result {
            Ok(_) | Err(SyncError::Blocked) => {}
            Err(error) => tracing::warn!(%error, "Editor vault sync failed"),
        }
    }
    clear(&engines, InactiveVault::Unavailable);
}
