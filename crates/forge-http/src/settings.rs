mod item;
mod local;
mod plan;
mod protocol;
mod work;

use artisan_account::{CoreMachineClient, MachineCredential};
use artisan_api::{EngineId, Event, Seq};
use forge_runs::Hub;
use forge_store::{
    AccountSettings, AppliedSetting, HeldSetting, Standing, Subscription, SyncProjects,
};
use item::{Item, Upload, fingerprint};
use local::{Local, Remotes};
use protocol::{Client, Outcome, RequestError};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use work::{Outgoing, Wanted, Work, subjects};

const INTERVAL: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_secs(1);
const MAX_ROUNDS: usize = 4;

#[derive(Debug, thiserror::Error)]
pub(crate) enum SyncError {
    #[error(transparent)]
    Remote(#[from] RequestError),
    #[error(transparent)]
    Local(#[from] local::ReadLocalError),
    #[error(transparent)]
    Held(#[from] forge_store::ReadAccountSettingsError),
    #[error(transparent)]
    Hold(#[from] forge_store::HoldAccountSettingsError),
}

type EnabledEngines = [Option<EngineId>; EngineId::ALL.len()];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Covered {
    through: Seq,
    enabled: EnabledEngines,
}

impl Covered {
    fn needs_check(self, hub: &Hub) -> bool {
        self.through != hub.store().head()
            || self
                .enabled
                .into_iter()
                .flatten()
                .any(|engine| hub.engines().needs_install(engine))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Round {
    Agreed(EnabledEngines),
    Waiting,
    Conflicted,
}

#[derive(Debug, thiserror::Error)]
enum TurnError {
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error(transparent)]
    Fleet(#[from] crate::fleet::FleetError),
}

#[derive(Debug, thiserror::Error)]
enum StartError {
    #[error(transparent)]
    Fleet(#[from] artisan_account::network::NetworkError),
    #[error(transparent)]
    Settings(#[from] RequestError),
}

struct Applied {
    key: String,
    revision: u32,
    item: Item,
    result: ApplyResult,
}

enum ApplyResult {
    Removed,
    Written { entry: Option<String> },
    Waiting(Standing),
}

pub(crate) struct Sync {
    hub: Hub,
    client: Client,
    remotes: Remotes,
    oversized: BTreeSet<(Item, String)>,
    failing: BTreeMap<String, u32>,
}

fn project_scope(held: &BTreeMap<String, HeldSetting>, pulled: &protocol::Pulled) -> SyncProjects {
    #[derive(serde::Deserialize)]
    struct SavedName {
        project: Option<serde::de::IgnoredAny>,
    }

    let incoming = pulled.entries.iter().any(|(key, change)| {
        held.get(key)
            .is_none_or(|prior| change.revision > prior.revision)
    });
    if incoming
        || held.values().any(|setting| match &setting.standing {
            Standing::Waiting { .. } => true,
            Standing::Applied(applied) => !matches!(
                serde_json::from_str::<SavedName>(&applied.name),
                Ok(SavedName { project: None })
            ),
            Standing::Removed => false,
        })
    {
        SyncProjects::All
    } else {
        SyncProjects::WithMemories
    }
}

fn same_batch(left: &Wanted, right: &Wanted) -> bool {
    left.value.is_some() == right.value.is_some()
        && matches!((&left.item, &right.item),
            (Item::Setting { key:a }, Item::Setting { key:b })
            | (Item::ModelConfig { model: a }, Item::ModelConfig { model: b })
            | (Item::HarnessConfig { engine: a }, Item::HarnessConfig { engine: b })
            | (Item::ModelGroups { engine: a }, Item::ModelGroups { engine: b })
            | (Item::DisabledSkill { id: a }, Item::DisabledSkill { id: b })
            if a != b)
}

fn fits_batch(group: &[Wanted]) -> bool {
    group.len() > 1
        && group
            .iter()
            .map(|change| change.entry.as_ref().map_or(0, String::len) as u64)
            .sum::<u64>()
            <= forge_store::SETTINGS_BYTES
}

async fn apply_batch(hub: &Hub, group: &[Wanted]) -> Result<(), local::ApplyError> {
    let (first, rest) = group
        .split_first()
        .expect("invariant: a settings batch has at least two edits");
    if matches!(first.item, Item::Setting { .. }) {
        let mut edits = Vec::with_capacity(group.len());
        for change in group {
            let Item::Setting { key } = &change.item else {
                unreachable!(
                    "invariant: grouped settings cannot contain {:?}",
                    change.item
                );
            };
            edits.push((
                key.clone(),
                local::checked_setting(key, change.value.clone())?,
            ));
        }
        hub.store().set_settings(edits).await?;
        return Ok(());
    }
    if matches!(first.item, Item::DisabledSkill { .. }) {
        let ids = group
            .iter()
            .map(|change| {
                let Item::DisabledSkill { id } = &change.item else {
                    unreachable!(
                        "invariant: grouped skill switches cannot contain {:?}",
                        change.item
                    );
                };
                id.clone()
            })
            .collect();
        hub.store()
            .set_skills_enabled(ids, first.value.is_none())
            .await?;
        return Ok(());
    }
    let (key, entry) = local::config_entry(&first.item, first.value.as_ref())?;
    let mut edits = Vec::with_capacity(group.len());
    edits.push((entry.to_owned(), first.value.clone()));
    for change in rest {
        let (other, entry) = local::config_entry(&change.item, change.value.as_ref())?;
        assert_eq!(
            key, other,
            "invariant: a sync batch targets one setting map"
        );
        edits.push((entry.to_owned(), change.value.clone()));
    }
    hub.store().set_map_entries(key, edits).await?;
    Ok(())
}

impl Sync {
    pub(crate) fn new(
        identity: crate::sync::MachineIdentity,
        hub: Hub,
        url: &str,
    ) -> Result<Self, RequestError> {
        Ok(Self {
            hub,
            client: Client::new(identity, url)?,
            remotes: Remotes::default(),
            oversized: BTreeSet::new(),
            failing: BTreeMap::new(),
        })
    }

    async fn snapshot(&self) -> Result<AccountSettings, SyncError> {
        self.hub
            .store()
            .account_settings(self.client.account())
            .await
            .map_err(SyncError::Held)
    }

    async fn hold(
        &self,
        held: BTreeMap<String, HeldSetting>,
        reached: Option<u32>,
    ) -> Result<(), SyncError> {
        self.hub
            .store()
            .hold_account_settings(self.client.account(), held, reached)
            .await?;
        Ok(())
    }

    async fn reconcile(&mut self, mut snapshot: AccountSettings) -> Result<Round, SyncError> {
        for attempt in 1..=MAX_ROUNDS {
            if attempt == MAX_ROUNDS {
                snapshot.cursor = None;
            }
            match self.round(snapshot).await? {
                round @ (Round::Agreed(_) | Round::Waiting) => return Ok(round),
                Round::Conflicted if attempt == MAX_ROUNDS => break,
                Round::Conflicted => snapshot = self.snapshot().await?,
            }
        }
        tracing::debug!("other computers kept changing the same settings; trying again later");
        Ok(Round::Conflicted)
    }

    async fn round(&mut self, snapshot: AccountSettings) -> Result<Round, SyncError> {
        let AccountSettings { cursor, held } = snapshot;
        let pulled = self.client.pull(cursor.unwrap_or(0)).await?;
        let scope = project_scope(&held, &pulled);
        let local = Local::read(&self.hub, &mut self.remotes, scope).await?;
        let cipher = self.client.cipher().await?;
        let here: BTreeMap<String, (&Item, &Value)> = local
            .values
            .iter()
            .map(|(item, value)| (cipher.key(&item.name()), (item, value)))
            .collect();
        let mut work = Work::default();
        for subject in subjects(&held, pulled.entries, here) {
            work.consider(&local, subject);
        }
        let Work {
            held: mut settled,
            wanted,
            pushes,
        } = work;
        let mut round = Round::Agreed(local.enabled);
        let refreshed;
        let pushes = if wanted.is_empty() {
            pushes
        } else {
            let applied = self.apply(&local, wanted).await;
            refreshed = Local::read(&self.hub, &mut self.remotes, SyncProjects::All).await?;
            round = Round::Agreed(refreshed.enabled);
            let pushes = pushes
                .into_iter()
                .map(|push| push.refresh(&refreshed.values))
                .collect();
            drop(local);
            for Applied {
                key,
                revision,
                item,
                result,
            } in applied
            {
                let standing = match (result, refreshed.values.get(&item)) {
                    (ApplyResult::Removed, _) => Standing::Removed,
                    (ApplyResult::Waiting(standing), _) => standing,
                    (ApplyResult::Written { .. }, Some(value)) => {
                        Standing::Applied(AppliedSetting {
                            name: item.name(),
                            fingerprint: fingerprint(value),
                        })
                    }
                    (ApplyResult::Written { entry }, None) => Standing::Waiting {
                        entry,
                        applied: None,
                    },
                };
                if matches!(standing, Standing::Waiting { .. }) {
                    round = Round::Waiting;
                }
                settled.insert(key, HeldSetting { revision, standing });
            }
            pushes
        };
        settled.retain(|key, setting| held.get(key) != Some(setting));
        if !settled.is_empty() || cursor != Some(pulled.reached) {
            self.hold(settled, Some(pulled.reached)).await?;
        }
        self.push(pushes, round).await
    }

    async fn apply(&mut self, local: &Local, mut wanted: Vec<Wanted>) -> Vec<Applied> {
        wanted.sort_by(|a, b| (a.value.is_some(), &a.item).cmp(&(b.value.is_some(), &b.item)));
        let (mut skills, mut servers) = (false, false);
        let mut outcomes = Vec::with_capacity(wanted.len());
        let mut wanted = wanted.into_iter();
        while let Some(group) = wanted.as_slice().chunk_by(same_batch).next() {
            let count = group.len();
            let grouped = fits_batch(group)
                && match apply_batch(&self.hub, group).await {
                    Ok(()) => true,
                    Err(error) => {
                        tracing::debug!(
                            count,
                            error = diagnostics::chain(&error),
                            "retrying grouped settings individually"
                        );
                        false
                    }
                };
            for Wanted {
                key,
                revision,
                item,
                entry,
                value,
                applied,
            } in wanted.by_ref().take(count)
            {
                let removing = value.is_none();
                let attempt = if grouped {
                    Ok(())
                } else {
                    local.apply(&self.hub, &item, value).await
                };
                let result = match attempt {
                    Ok(()) => {
                        skills |= matches!(item, Item::DisabledSkill { .. });
                        servers |= matches!(item, Item::Server { .. });
                        self.failing.remove(&key);
                        if removing {
                            ApplyResult::Removed
                        } else {
                            ApplyResult::Written { entry }
                        }
                    }
                    Err(error) => {
                        if self.failing.insert(key.clone(), revision) != Some(revision) {
                            tracing::warn!(
                                %key,
                                revision,
                                error = diagnostics::chain(&error),
                                "an account setting doesn't work on this computer yet"
                            );
                        }
                        ApplyResult::Waiting(Standing::Waiting { entry, applied })
                    }
                };
                outcomes.push(Applied {
                    key,
                    revision,
                    item,
                    result,
                });
            }
        }
        if skills && let Err(error) = self.hub.extensions().reconcile_skills().await {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "turned skills on or off but couldn't change the engines yet; the next launch does"
            );
        }
        if servers {
            self.hub.mcp().check_auth().await;
        }
        outcomes
    }

    async fn push(
        &mut self,
        outgoing: Vec<Outgoing<'_>>,
        mut round: Round,
    ) -> Result<Round, SyncError> {
        let cipher = self.client.cipher().await?;
        let mut edits = Vec::with_capacity(outgoing.len());
        let mut standings = BTreeMap::new();
        for Outgoing {
            previous,
            item,
            key,
            upload,
        } in outgoing
        {
            let (standing, value) = match upload {
                Some((fingerprint, payload)) => (
                    Standing::Applied(AppliedSetting {
                        name: item.name(),
                        fingerprint,
                    }),
                    Some(payload),
                ),
                None => (Standing::Removed, None),
            };
            let print = match &standing {
                Standing::Applied(applied) => applied.fingerprint.clone(),
                Standing::Removed | Standing::Waiting { .. } => String::new(),
            };
            let large = (item, print);
            if self.oversized.contains(&large) {
                continue;
            }
            let entry = value.map(|value| Upload {
                item: &large.0,
                value,
            });
            if let Ok(edit) = cipher.edit(key.clone(), previous, entry.as_ref())? {
                edits.push(edit);
                standings.insert(key, standing);
            } else {
                tracing::warn!(item = ?large.0, "too large to share with other computers; it stays on this one");
                self.oversized.insert(large);
            }
        }
        let mut held = BTreeMap::new();
        for Outcome { key, revision } in self.client.push(&edits).await? {
            let Some(standing) = standings.remove(&key) else {
                return Err(RequestError::UnknownResult { key }.into());
            };
            match revision {
                Some(revision) => {
                    held.insert(key, HeldSetting { revision, standing });
                }
                None => round = Round::Conflicted,
            }
        }
        if !held.is_empty() {
            self.hold(held, None).await?;
        }
        Ok(round)
    }
}

async fn synchronize(
    sync: &mut Sync,
    fleet: &CoreMachineClient,
    applied_fleet: &mut Option<u64>,
) -> Result<Option<Covered>, TurnError> {
    let through = sync.hub.store().head();
    let snapshot = sync.snapshot().await?;
    let checked_fleet = snapshot.cursor.is_none();
    if checked_fleet {
        crate::fleet::reconcile(&sync.hub, fleet, applied_fleet).await?;
    }
    match sync.reconcile(snapshot).await {
        Ok(Round::Agreed(enabled)) => Ok(Some(Covered { through, enabled })),
        Ok(Round::Waiting | Round::Conflicted) => Ok(None),
        Err(SyncError::Remote(RequestError::Unsupported)) => {
            if !checked_fleet {
                crate::fleet::reconcile(&sync.hub, fleet, applied_fleet).await?;
            }
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

async fn provision(hub: &Hub, mut synced: watch::Receiver<Option<Covered>>) {
    while synced.changed().await.is_ok() {
        let covered = *synced.borrow_and_update();
        install_engines(hub, covered).await;
    }
}

async fn install_engines(hub: &Hub, covered: Option<Covered>) {
    if covered.is_some_and(|snapshot| !snapshot.needs_check(hub)) {
        return;
    }
    let keys = EngineId::ALL.map(EngineId::enabled_setting);
    let mut settings = match hub.store().settings(&keys).await {
        Ok(settings) => Some(settings),
        Err(error) => {
            tracing::debug!(
                error = diagnostics::chain(&error),
                "reading engine settings individually"
            );
            None
        }
    };
    for engine in EngineId::ALL {
        let key = engine.enabled_setting();
        let wanted = match &settings {
            Some(values) => values.get(key) == Some(&Value::Bool(true)),
            None => match hub.store().setting(key).await {
                Ok(value) => value == Some(Value::Bool(true)),
                Err(error) => {
                    tracing::warn!(%engine, error = diagnostics::chain(&error), "couldn't read whether an engine is on");
                    false
                }
            },
        };
        if wanted && hub.engines().needs_install(engine) {
            settings = None;
            if let Err(error) = hub.engines().install(engine).await {
                tracing::warn!(%engine, error = diagnostics::chain(&error), "could not install an engine the account uses");
            }
        }
    }
}

fn shared_setting(event: &Event) -> bool {
    matches!(event, Event::Setting { key, .. } if local::shares(key))
}

async fn changed(changes: &mut Subscription, covered: Option<Covered>) {
    loop {
        match changes.recv().await {
            Ok(event)
                if event
                    .seq
                    .zip(covered)
                    .is_some_and(|(seq, round)| seq <= round.through) => {}
            Ok(_) | Err(RecvError::Lagged(_)) => return,
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

async fn keep_synced(
    mut sync: Sync,
    fleet: CoreMachineClient,
    synced: watch::Sender<Option<Covered>>,
) {
    let mut changes = sync.hub.store().subscribe_only(shared_setting);
    let mut applied_fleet = None;
    let mut failure = None;
    loop {
        let covered = match synchronize(&mut sync, &fleet, &mut applied_fleet).await {
            Ok(covered) => {
                failure = None;
                synced.send_modify(|latest| *latest = covered);
                covered
            }
            Err(error) => {
                let error = diagnostics::chain(&error);
                if failure.as_ref() != Some(&error) {
                    tracing::warn!(machine = fleet.machine_id(), %error, "could not share settings between computers");
                }
                failure = Some(error);
                None
            }
        };
        tokio::select! {
            () = tokio::time::sleep(INTERVAL) => {}
            () = changed(&mut changes, covered) => tokio::time::sleep(SETTLE).await,
        }
    }
}

pub(crate) async fn run(
    identity: crate::sync::MachineIdentity,
    hub: Hub,
    shutdown: tokio_util::sync::CancellationToken,
) {
    let machine = identity.machine_id.clone();
    let base_url = crate::core::core_base_url(None);
    let clients = CoreMachineClient::new(
        &base_url,
        MachineCredential::new(
            identity.account_id.clone(),
            identity.machine_id.clone(),
            identity.secret,
        ),
    )
    .map_err(StartError::from)
    .and_then(|fleet| Ok((Sync::new(identity, hub.clone(), &base_url)?, fleet)));
    let (sync, fleet) = match clients {
        Ok(clients) => clients,
        Err(error) => {
            tracing::warn!(%machine, error = diagnostics::chain(&error), "settings stay on this computer");
            return;
        }
    };
    let (synced, turns) = watch::channel(None);
    tokio::select! {
        () = shutdown.cancelled() => {}
        () = keep_synced(sync, fleet, synced) => {}
        () = provision(&hub, turns) => {}
    }
}

#[cfg(test)]
#[path = "../tests/settings/sync.rs"]
mod tests;
