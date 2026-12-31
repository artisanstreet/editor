mod protocol;
mod state;
mod storage;

use crate::sync::{MachineIdentityError, load_machine_identity};
use artisan_api::{EngineId, InstallState, SignInState};
use forge_engines::credentials::{
    AccessError, Duplicate, InvalidSlot, Login, RenewError, Renewal, Slot, Stored,
};
use forge_engines::{EngineChange, Engines};
use protocol::{Client, Endpoint, Entry, RequestError};
use state::{Action, Local, Origin, Record, Settlement, Status};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use storage::{Storage, StoreError};
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

const INTERVAL: Duration = Duration::from_secs(60);
const REVOKED_INTERVAL: Duration = Duration::from_secs(5);
const REVOKED_PATIENCE: Duration = Duration::from_secs(180);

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
    #[error(transparent)]
    Renew(#[from] RenewError),
    #[error("{engine} kept its login unchanged when asked to renew it")]
    Unrenewed { engine: EngineId },
    #[error(
        "{engine} signed this computer out and no newer sign-in is synced; sign in again on any computer"
    )]
    Revoked { engine: EngineId },
}

impl SyncError {
    const fn expected(&self) -> bool {
        matches!(
            self,
            Self::Changed
                | Self::Local(AccessError::Changed { .. })
                | Self::Renew(RenewError::Changed { .. })
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Subject {
    Sync,
    Slot(Slot),
}

#[derive(Default)]
struct Reports {
    open: HashMap<Subject, String>,
    revoked: HashMap<Subject, tokio::time::Instant>,
}

impl Reports {
    fn interval(&self, now: tokio::time::Instant) -> Duration {
        if self
            .revoked
            .values()
            .any(|since| now.duration_since(*since) < REVOKED_PATIENCE)
        {
            REVOKED_INTERVAL
        } else {
            INTERVAL
        }
    }

    fn failed(&mut self, subject: Subject, error: &SyncError) {
        let text = diagnostics::chain(error);
        if matches!(error, SyncError::Revoked { .. }) {
            self.revoked
                .entry(subject.clone())
                .or_insert_with(tokio::time::Instant::now);
        }
        if error.expected() {
            tracing::debug!(?subject, error = text, "engine sign-in sync deferred");
            return;
        }
        if self.open.get(&subject) != Some(&text) {
            tracing::warn!(?subject, error = text, "engine sign-in sync failed");
            self.open.insert(subject, text);
        }
    }

    fn succeeded(&mut self, subject: &Subject) {
        self.revoked.remove(subject);
        if self.open.remove(subject).is_some() {
            tracing::info!(?subject, "engine sign-in sync recovered");
        }
    }
}

fn observe<'a>(
    stored: &Stored,
    fingerprint: Option<&'a str>,
    now: artisan_api::Timestamp,
) -> Local<'a> {
    match (stored, fingerprint) {
        (Stored::Present(login), Some(fingerprint)) => Local::Present {
            fingerprint,
            due: login.renews_at().is_some_and(|at| at <= now),
        },
        (Stored::Revoked, None) => Local::Revoked,
        (Stored::Absent, None) => Local::Absent,
        (Stored::Present(_), None) | (Stored::Absent | Stored::Revoked, Some(_)) => {
            unreachable!("invariant: a fingerprint exists exactly for a present login")
        }
    }
}

struct Sync<'a> {
    data: &'a Path,
    engines: &'a Engines,
    client: Client<'a>,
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
        self.publish(slot, previous, at, login).await
    }

    async fn publish(
        &self,
        slot: &Slot,
        previous: Option<&Record>,
        at: u32,
        login: &Login,
    ) -> Result<(), SyncError> {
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
        self.adopt(slot, local, revision, login).await
    }

    async fn adopt(
        &self,
        slot: &Slot,
        local: Option<&Login>,
        revision: u32,
        login: Login,
    ) -> Result<(), SyncError> {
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

    async fn renew(
        &self,
        slot: &Slot,
        previous: Option<&Record>,
        revision: u32,
        login: &Login,
    ) -> Result<(), SyncError> {
        let engine = slot.engine();
        if !self.client.renew(slot, revision).await? {
            return Ok(());
        }
        self.current()?;
        match self.engines.renew_credential(slot, login).await? {
            Renewal::Renewed(renewed) => {
                self.publish(slot, previous, revision, &renewed).await?;
                tracing::info!(%engine, seat = slot.name(), revision, "renewed the engine sign-in for every computer");
                Ok(())
            }
            Renewal::Unchanged => Err(SyncError::Unrenewed { engine }),
            Renewal::Revoked => Err(SyncError::Revoked { engine }),
        }
    }

    async fn reconcile(&self, slot: &Slot, remote: Option<&Entry>) -> Result<bool, SyncError> {
        self.current()?;
        let record = self.storage.record(slot)?;
        let previous = record.as_ref();
        let engine = slot.engine();
        let stored = self.engines.credential(slot).await?;
        let local = stored.login();
        let hash = local.map(Login::fingerprint);
        let removing = self.storage.removing(slot, previous)?;
        let action = state::plan(
            self.client.account(),
            previous,
            remote,
            observe(&stored, hash.as_deref(), artisan_api::now()),
            removing,
        );
        match action {
            Action::Keep => {}
            Action::Stale => return Err(SyncError::Stale { engine }),
            Action::Revoked => return Err(SyncError::Revoked { engine }),
            Action::Renew(revision) => {
                let login = local.expect("invariant: renewing requires a local engine login");
                self.renew(slot, previous, revision, login).await?;
            }
            Action::Detach => {
                if local.is_some() {
                    self.engines.replace_credential(slot, local, None).await?;
                }
                self.storage.detach(slot)?;
                if let Some(entry) = remote.filter(|entry| entry.available) {
                    self.restore(slot, None, entry.revision).await?;
                }
                return Ok(true);
            }
            Action::Save(at) => {
                let login = local.expect("invariant: saving requires a local engine login");
                self.save(slot, previous, at, login).await?;
            }
            Action::Apply(revision) => {
                self.restore(slot, local, revision).await?;
                if stored == Stored::Revoked {
                    tracing::info!(%engine, seat = slot.name(), revision, "replaced a sign-in the provider revoked with the synced one");
                }
                return Ok(true);
            }
            Action::Compare(revision) => {
                let login = self.client.read(slot, revision).await?;
                let mine = local.expect("invariant: comparing requires a local engine login");
                let fingerprint = hash.expect("invariant: comparing requires a local engine login");
                match state::settle(*mine == login, mine.age_against(&login)) {
                    Settlement::Bind => self.remember(
                        slot,
                        revision,
                        Status::Bound {
                            fingerprint,
                            origin: Origin::Local,
                        },
                    )?,
                    Settlement::Adopt => {
                        self.adopt(slot, local, revision, login).await?;
                        tracing::info!(%engine, seat = slot.name(), revision, "replaced this computer's sign-in with the newer synced one");
                        return Ok(true);
                    }
                    Settlement::Publish => {
                        self.save(slot, previous, revision, mine).await?;
                        tracing::info!(%engine, seat = slot.name(), revision, "shared this computer's newer sign-in with every computer");
                    }
                    Settlement::Diverge => {
                        self.remember(slot, revision, Status::Independent { fingerprint })?;
                        tracing::warn!(%engine, seat = slot.name(), revision, "kept this computer's own sign-in because it is not a copy of the synced one");
                    }
                }
            }
            Action::Remove(at) => {
                self.current()?;
                let revision = self.client.write(slot, at, None).await?;
                self.remember(slot, revision, Status::Removed)?;
            }
            Action::Clear(revision) => {
                self.engines.replace_credential(slot, local, None).await?;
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
    for account in engines.pooled_account_ids(engine) {
        selected.push(Slot::pooled(engine, account)?);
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

async fn merge_duplicates(data: &Path, engines: &Engines) {
    for engine in EngineId::ALL {
        if engines.binary(engine).is_none() {
            continue;
        }
        let duplicates = match engines.duplicate_accounts(engine).await {
            Ok(duplicates) => duplicates,
            Err(error) => {
                tracing::debug!(%engine, error = %diagnostics::chain(&error), "looking for duplicate accounts deferred");
                continue;
            }
        };
        for duplicate in duplicates {
            match merge(data, engines, &duplicate).await {
                Ok(false) => {}
                Ok(true) => {
                    tracing::info!(%engine, kept = duplicate.kept.name(), removed = duplicate.extra.name(), "merged two sign-ins of one account");
                }
                Err(error) => {
                    tracing::warn!(%engine, seat = duplicate.extra.name(), error = %diagnostics::chain(&error), "couldn't merge two sign-ins of one account");
                }
            }
        }
    }
}

async fn merge(data: &Path, engines: &Engines, duplicate: &Duplicate) -> Result<bool, SyncError> {
    if load_machine_identity(data)?.is_some() {
        let storage = Storage::open(data).await?;
        let synced = storage
            .record(&duplicate.extra)?
            .is_some_and(|record| matches!(record.status, Status::Bound { .. }));
        if !synced {
            return Ok(false);
        }
        storage.request_removal(&duplicate.extra)?;
    }
    engines.merge_duplicate(duplicate).await?;
    Ok(true)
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
    let stored = engines.credential(slot).await?;
    let local = stored.login();
    if record.restored(local.map(Login::fingerprint).as_deref()) {
        engines.replace_credential(slot, local, None).await?;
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
    reports: &mut Reports,
    endpoint: &mut Endpoint<'_>,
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
        client: endpoint.client(machine)?,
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
                    reports.succeeded(&Subject::Slot(slot.clone()));
                    refresh |= applied;
                    if let Some(tracker) = observed.as_deref_mut() {
                        refresh |= tracker.update(&sync, &slot)?;
                    }
                }
                Err(SyncError::Changed) => return Err(SyncError::Changed),
                Err(error) => reports.failed(Subject::Slot(slot), &error),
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
    let mut reports = Reports::default();
    if let Err(error) = synchronize(
        data,
        engines,
        None,
        &mut reports,
        &mut Endpoint::new(&crate::core::core_base_url(core)),
    )
    .await
    {
        reports.failed(Subject::Sync, &error);
    }
}

#[derive(PartialEq)]
struct Accounts {
    install: InstallState,
    primary: SignInState,
    pooled: Vec<(artisan_api::AccountId, SignInState)>,
}

fn accounts(engines: &Engines) -> [Accounts; EngineId::ALL.len()] {
    EngineId::ALL.map(|engine| Accounts {
        install: engines.install_state(engine),
        primary: engines.sign_in_state(engine),
        pooled: engines.pooled_sign_ins(engine),
    })
}

async fn watch(data: PathBuf, engines: Engines) {
    let mut changes = engines.subscribe();
    let base_url = crate::core::core_base_url(None);
    let mut endpoint = Endpoint::new(&base_url);
    let mut observed = Observed::default();
    let mut reports = Reports::default();
    loop {
        let before = accounts(&engines);
        match synchronize(
            &data,
            &engines,
            Some(&mut observed),
            &mut reports,
            &mut endpoint,
        )
        .await
        {
            Ok(()) => reports.succeeded(&Subject::Sync),
            Err(error) => reports.failed(Subject::Sync, &error),
        }
        merge_duplicates(&data, &engines).await;
        let now = tokio::time::Instant::now();
        let due = now + reports.interval(now);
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
