mod protocol;
mod state;
mod storage;

use crate::sync::{MachineIdentityError, load_machine_identity};
use artisan_api::{EngineId, InstallState, SignInState};
use forge_engines::credentials::{AccessError, InvalidSlot, Login, Slot};
use forge_engines::{EngineChange, Engines};
use protocol::{Client, Entry, RequestError};
use state::{Action, Origin, Record, Status};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use storage::{Storage, StoreError};
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

const INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Identity(#[from] MachineIdentityError),
    #[error(transparent)]
    Local(#[from] AccessError),
    #[error(transparent)]
    Slot(#[from] InvalidSlot),
    #[error(transparent)]
    Storage(#[from] StoreError),
    #[error(transparent)]
    Remote(#[from] RequestError),
    #[error("the enrolled computer changed during engine sign-in")]
    Changed,
    #[error("the saved login for {engine} is older than the applied revision")]
    Stale { engine: EngineId },
}

struct Sync<'a> {
    data: &'a Path,
    engines: &'a Engines,
    client: Client,
    storage: Storage,
}

impl Sync<'_> {
    fn current(&self) -> Result<(), SyncError> {
        if !load_machine_identity(self.data)?.is_some_and(|machine| self.client.matches(&machine)) {
            return Err(SyncError::Changed);
        }
        Ok(())
    }

    fn remember(&self, slot: &Slot, revision: u32, status: Status) -> Result<(), SyncError> {
        self.storage.save(
            slot,
            &Record {
                account: self.client.account().to_owned(),
                revision,
                status,
            },
        )?;
        self.current()
    }

    async fn save(
        &self,
        slot: &Slot,
        previous: Option<&Record>,
        at: u32,
        login: &Login,
    ) -> Result<(), SyncError> {
        if !matches!(
            self.engines.verify_login(slot).await?,
            SignInState::SignedIn { .. }
        ) {
            return Err(AccessError::Rejected {
                engine: slot.engine(),
            }
            .into());
        }
        self.current()?;
        let revision = self.client.write(slot, at, Some(login)).await?;
        let origin = match previous.map(|record| &record.status) {
            Some(Status::Bound { origin, .. }) => *origin,
            Some(Status::Independent { .. } | Status::Removed) | None => Origin::Local,
        };
        self.remember(
            slot,
            revision,
            Status::Bound {
                fingerprint: login.fingerprint(),
                origin,
            },
        )
    }

    async fn restore(
        &self,
        slot: &Slot,
        local: Option<&Login>,
        revision: u32,
    ) -> Result<(), SyncError> {
        let login = self.client.read(slot, revision).await?;
        self.current()?;
        if local != Some(&login) {
            self.engines
                .replace_credential(slot, local, Some(&login))
                .await?;
        }
        self.remember(
            slot,
            revision,
            Status::Bound {
                fingerprint: login.fingerprint(),
                origin: Origin::Restored,
            },
        )
    }

    async fn reconcile(&self, slot: &Slot, remote: Option<&Entry>) -> Result<bool, SyncError> {
        self.current()?;
        let record = self.storage.record(slot)?;
        let previous = record.as_ref();
        let engine = slot.engine();
        let local = self.engines.credential(slot).await?;
        let hash = local.as_ref().map(Login::fingerprint);
        let removing = self.storage.removing(slot, previous)?;
        let action = state::plan(
            self.client.account(),
            previous,
            remote,
            hash.as_deref(),
            removing,
        );
        match action {
            Action::Keep => {}
            Action::Stale => return Err(SyncError::Stale { engine }),
            Action::Detach => {
                if local.is_some() {
                    self.engines
                        .replace_credential(slot, local.as_ref(), None)
                        .await?;
                }
                self.storage.detach(slot)?;
                if let Some(entry) = remote.filter(|entry| entry.available) {
                    self.restore(slot, None, entry.revision).await?;
                }
                return Ok(true);
            }
            Action::Save(at) => {
                let login = local
                    .as_ref()
                    .expect("invariant: saving requires a local engine login");
                self.save(slot, previous, at, login).await?;
            }
            Action::Apply(revision) => {
                self.restore(slot, local.as_ref(), revision).await?;
                return Ok(true);
            }
            Action::Compare(revision) => {
                let login = self.client.read(slot, revision).await?;
                let fingerprint = hash.expect("invariant: comparing requires a local engine login");
                let status = if local.as_ref() == Some(&login) {
                    Status::Bound {
                        fingerprint,
                        origin: Origin::Local,
                    }
                } else {
                    Status::Independent { fingerprint }
                };
                self.remember(slot, revision, status)?;
            }
            Action::Remove(at) => {
                self.current()?;
                let revision = self.client.write(slot, at, None).await?;
                self.remember(slot, revision, Status::Removed)?;
            }
            Action::Clear(revision) => {
                self.engines
                    .replace_credential(slot, local.as_ref(), None)
                    .await?;
                self.remember(slot, revision, Status::Removed)?;
                return Ok(true);
            }
            Action::Acknowledge(revision) => self.remember(slot, revision, Status::Removed)?,
        }
        Ok(false)
    }
}

fn slots(engines: &Engines, engine: EngineId, entries: &[Entry]) -> Result<Vec<Slot>, InvalidSlot> {
    let mut selected = vec![Slot::primary(engine)];
    for account in engines.status(engine).accounts {
        selected.push(Slot::pooled(engine, account.id)?);
    }
    for entry in entries.iter().filter(|entry| entry.slot.engine() == engine) {
        if !selected.contains(&entry.slot) {
            selected.push(entry.slot.clone());
        }
    }
    Ok(selected)
}

pub async fn removing(data: &Path, slot: &Slot) -> Result<(), SyncError> {
    if load_machine_identity(data)?.is_some() {
        Storage::open(data).await?.request_removal(slot)?;
    }
    Ok(())
}

async fn release(
    storage: &Storage,
    engines: &Engines,
    slot: &Slot,
    active: Option<&str>,
) -> Result<(), SyncError> {
    let Some(record) = storage.record(slot)? else {
        return Ok(());
    };
    if active == Some(record.account.as_str())
        || !matches!(
            record.status,
            Status::Bound {
                origin: Origin::Restored,
                ..
            }
        )
    {
        return Ok(());
    }
    let local = engines.credential(slot).await?;
    if record.restored(local.as_ref().map(Login::fingerprint).as_deref()) {
        engines
            .replace_credential(slot, local.as_ref(), None)
            .await?;
        storage.detach(slot)?;
    }
    Ok(())
}

async fn release_imports(
    storage: &Storage,
    engines: &Engines,
    installed: &[EngineId],
    active: Option<&str>,
) -> Result<(), SyncError> {
    for &engine in installed {
        for slot in slots(engines, engine, &[])? {
            if let Err(error) = release(storage, engines, &slot, active).await {
                tracing::debug!(%engine, %error, "engine sign-in cleanup deferred");
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Observed {
    slots: HashMap<Slot, Record>,
}

impl Observed {
    fn update(&mut self, sync: &Sync<'_>, slot: &Slot) -> Result<bool, SyncError> {
        let record = sync.storage.record(slot)?;
        if self.slots.get(slot) == record.as_ref() {
            return Ok(false);
        }
        sync.engines.reconcile_login(slot)?;
        if let Some(current) = record {
            self.slots.insert(slot.clone(), current);
        } else {
            self.slots.remove(slot);
        }
        Ok(true)
    }
}

async fn synchronize(
    data: &Path,
    engines: &Engines,
    mut observed: Option<&mut Observed>,
    base_url: &str,
) -> Result<(), SyncError> {
    if load_machine_identity(data)?.is_none() && !data.join("engine-logins").is_dir() {
        return Ok(());
    }
    let installed = EngineId::ALL
        .into_iter()
        .filter(|engine| engines.binary(*engine).is_some())
        .collect::<Vec<_>>();
    if installed.is_empty() {
        return Ok(());
    }
    let storage = Storage::open(data).await?;
    let Some(machine) = load_machine_identity(data)? else {
        return release_imports(&storage, engines, &installed, None).await;
    };
    let sync = Sync {
        data,
        engines,
        client: Client::new(machine, base_url)?,
        storage,
    };
    let entries = match sync.client.list().await {
        Ok(entries) => entries,
        Err(error) => {
            sync.current()?;
            let denied = matches!(
                error,
                RequestError::Refused {
                    status: reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN,
                } | RequestError::Account
            );
            let active = (!denied).then_some(sync.client.account());
            release_imports(&sync.storage, engines, &installed, active).await?;
            return Err(error.into());
        }
    };
    let mut changed = Vec::new();
    for engine in installed {
        let mut refresh = matches!(engines.install_state(engine), InstallState::Absent);
        for slot in slots(engines, engine, &entries)? {
            let remote = entries.iter().find(|entry| entry.slot == slot);
            match sync.reconcile(&slot, remote).await {
                Ok(applied) => {
                    refresh |= applied;
                    if let Some(tracker) = observed.as_deref_mut() {
                        refresh |= tracker.update(&sync, &slot)?;
                    }
                }
                Err(SyncError::Changed) => return Err(SyncError::Changed),
                Err(error) => tracing::debug!(%engine, %error, "engine sign-in sync deferred"),
            }
        }
        if observed.is_some() && refresh {
            changed.push(engine);
        }
    }
    drop(sync);
    for engine in changed {
        engines.refresh(engine).await;
        engines.changed(engine);
    }
    Ok(())
}

pub async fn apply(data: &Path, engines: &Engines, core: Option<&str>) {
    if let Err(error) = synchronize(data, engines, None, &crate::core::core_base_url(core)).await {
        tracing::debug!(%error, "engine sign-in sync deferred");
    }
}

#[derive(PartialEq)]
struct Accounts {
    install: InstallState,
    primary: SignInState,
    pooled: Vec<(artisan_api::AccountId, SignInState)>,
}

fn accounts(engines: &Engines) -> [Accounts; EngineId::ALL.len()] {
    EngineId::ALL.map(|engine| {
        let current = engines.status(engine);
        Accounts {
            install: current.install,
            primary: current.sign_in,
            pooled: current
                .accounts
                .into_iter()
                .map(|account| (account.id, account.sign_in))
                .collect(),
        }
    })
}

async fn watch(data: PathBuf, engines: Engines) {
    let mut changes = engines.subscribe();
    let base_url = crate::core::core_base_url(None);
    let mut observed = Observed::default();
    loop {
        let before = accounts(&engines);
        if let Err(error) = synchronize(&data, &engines, Some(&mut observed), &base_url).await {
            tracing::debug!(%error, "engine sign-in sync deferred");
        }
        let due = tokio::time::Instant::now() + INTERVAL;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(due) => break,
                next = changes.recv() => match next {
                    Ok(EngineChange::SignIn { sign_in: SignInState::SignedIn { .. } | SignInState::SignedOut, .. }
                      | EngineChange::Install { install: InstallState::Installed { .. }, .. }
                      | EngineChange::Full(_)) => {
                        if accounts(&engines) != before {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => break,
                    Ok(EngineChange::SignIn { .. } | EngineChange::Install { .. }
                        | EngineChange::Usage { .. } | EngineChange::Discovery { .. }) => {}
                    Err(RecvError::Closed) => return,
                },
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        changes = changes.resubscribe();
    }
}

pub(crate) async fn run(data: PathBuf, engines: Engines, shutdown: CancellationToken) {
    tokio::select! {
        () = shutdown.cancelled() => {}
        () = watch(data, engines) => {}
    }
}

#[cfg(all(test, unix))]
#[path = "../tests/credentials/sync.rs"]
mod tests;
