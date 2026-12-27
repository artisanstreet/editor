use super::{AbortOnDropHandle, Account, Message, access, config_file, runtime};
use crate::core::{Problem, account::LocalForge};
use artisan_account::network::fleet::{
    Fleet, FleetError, FleetSync, Preferences, Update, outbox::Outbox,
};
use std::time::Duration;

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Saved {
    current: Option<Fleet>,
    #[serde(flatten)]
    outbox: Outbox,
    finished: Option<String>,
}

#[derive(Default)]
pub(super) struct Replica {
    saved: Saved,
    generation: u64,
    task: Option<AbortOnDropHandle<()>>,
    error: Option<Problem>,
    writing: bool,
}

impl Account {
    fn replica_path(&self) -> std::path::PathBuf {
        let id = &self
            .profile()
            .expect("invariant: fleet settings belong to a signed-in account")
            .account_id;
        access::account_path(&self.files.dir, &self.base_url, id).with_extension("fleet.json")
    }

    pub(super) fn reset_fleet(&mut self) {
        self.replica = Replica {
            generation: self.replica.generation + 1,
            ..Replica::default()
        };
        if self.profile().is_some() {
            match config_file::read(&self.replica_path()) {
                Ok(saved) => self.replica.saved = saved,
                Err(error) => {
                    self.replica.error =
                        Some(Problem::caused_by("Couldn't read fleet settings.", &error));
                    return;
                }
            }
            self.refresh_fleet();
        }
    }

    fn persist_fleet(&mut self) -> bool {
        match config_file::write(&self.replica_path(), &self.replica.saved) {
            Ok(()) => true,
            Err(error) => {
                self.replica.error =
                    Some(Problem::caused_by("Couldn't save setup progress.", &error));
                false
            }
        }
    }

    pub fn setup_complete(&self) -> bool {
        match self.local {
            Some(super::LocalAccount::Active { .. }) => return true,
            Some(super::LocalAccount::SettingUp) => return false,
            Some(super::LocalAccount::Upgrading { .. }) => return self.is_local(),
            None => {}
        }
        self.replica
            .saved
            .finished
            .as_ref()
            .is_some_and(|id| match self.local_forge() {
                LocalForge::Enrolled { machine_id } => *id == machine_id,
                LocalForge::Unknown => true,
                LocalForge::Unenrolled
                | LocalForge::Pending
                | LocalForge::Claimed { .. }
                | LocalForge::OtherAccount
                | LocalForge::Revoked { .. } => false,
            })
    }

    pub fn finish_setup(&mut self) {
        if self.local == Some(super::LocalAccount::SettingUp) {
            self.save_local(Some(super::LocalAccount::Active { marketplace: false }));
        } else if let LocalForge::Enrolled { machine_id } = self.local_forge() {
            let previous = self.replica.saved.finished.replace(machine_id);
            if !self.persist_fleet() {
                self.replica.saved.finished = previous;
            } else if self.upgrading() {
                self.save_local(None);
            }
        }
    }

    pub fn fleet(&self) -> Option<&Fleet> {
        self.replica.saved.current.as_ref()
    }

    pub fn fleet_error(&self) -> Option<&Problem> {
        self.replica.error.as_ref()
    }

    pub fn publishing_fleet(&self) -> bool {
        self.replica.saved.outbox.publishing()
    }

    pub fn pairing(&self) -> bool {
        self.forge.is_some()
    }

    pub(in crate::core) fn editor_preferences(
        &self,
        fleet: &Fleet,
    ) -> Vec<(&'static str, serde_json::Value)> {
        self.replica.saved.outbox.editor_values(fleet)
    }

    fn effective_preferences(&self) -> Preferences {
        let mut preferences = self
            .fleet()
            .map_or_else(Preferences::default, |fleet| fleet.preferences.clone());
        self.replica.saved.outbox.overlay(&mut preferences);
        preferences
    }

    pub fn publish_host_preferences(
        &mut self,
        machine: &str,
        change: impl FnOnce(&mut Preferences),
    ) {
        if self
            .profile()
            .is_some_and(|profile| access::live_machine(profile, machine).is_some())
            && self.fleet().is_some_and(|fleet| fleet.revision > 0)
        {
            let mut preferences = self.effective_preferences();
            change(&mut preferences);
            self.replica
                .saved
                .outbox
                .retain_changes(self.fleet(), &mut preferences);
            self.publish_fleet(preferences, false);
        }
    }

    pub(crate) fn publish_preference(&mut self, key: &str, value: &serde_json::Value) {
        let shared =
            self.publishing_fleet() || self.fleet().is_some_and(|fleet| fleet.revision > 0);
        if shared && !self.replica.saved.outbox.matches(self.fleet(), key, value) {
            let mut changes = Preferences::default();
            changes.record(key, value);
            self.publish_fleet(changes, false);
        }
    }

    pub fn publish_fleet(&mut self, preferences: Preferences, initialize: bool) {
        if preferences.is_empty() || self.profile().is_none() {
            return;
        }
        self.replica.saved.outbox.queue(preferences, initialize);
        self.persist_fleet();
        if !self.replica.writing {
            self.refresh_fleet();
        }
    }

    pub fn refresh_fleet(&mut self) {
        if !self.replica.writing {
            self.request_fleet(Duration::ZERO);
        }
    }

    pub(super) fn stop_fleet(&mut self) {
        self.replica.generation += 1;
        self.replica.task = None;
        self.replica.writing = false;
    }

    fn request_fleet(&mut self, delay: Duration) {
        if !self.network.online() {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        let http = self.http.clone();
        let sender = self.delivery.sender();
        self.replica.generation += 1;
        let generation = self.replica.generation;
        let update = self.replica.saved.outbox.next_write();
        self.replica.writing = update.is_some() && delay.is_zero();
        self.replica.task = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            if !delay.is_zero()
                && let Err(error) = artisan_runtime::sleep(delay).await
            {
                tracing::warn!(generation, %error, "couldn't schedule fleet sync");
                return;
            }
            let sync = match update.as_ref() {
                Some(pending) => FleetSync::Write(pending),
                None => FleetSync::Read,
            };
            let result = http.fleet(&session, sync).await;
            sender
                .offer(Message::Fleet(generation, update, result))
                .await;
        })));
    }

    pub(super) fn received_fleet(
        &mut self,
        generation: u64,
        sent: Option<Update>,
        result: Result<Fleet, FleetError>,
    ) {
        if self.replica.generation != generation {
            return;
        }
        self.replica.writing = false;
        let delay = self.replica.saved.outbox.settle(sent.as_ref(), &result);
        match (result, sent) {
            (Ok(state), sent) => {
                let changed = self
                    .fleet()
                    .is_none_or(|old| old.revision != state.revision);
                let retry = self.replica.error.take().is_some();
                self.replica.saved.current = Some(state);
                if changed || retry || sent.is_some() {
                    self.persist_fleet();
                    self.changed();
                }
            }
            (Err(FleetError::Refused(_)), Some(_)) => {
                self.persist_fleet();
                self.changed();
            }
            (
                Err(
                    error @ (FleetError::Refused(_)
                    | FleetError::Unauthorized(_)
                    | FleetError::Unavailable(_)),
                ),
                Some(_) | None,
            ) => {
                self.replica.error =
                    Some(Problem::caused_by("Couldn't sync fleet settings.", &error));
                self.changed();
            }
        }
        self.request_fleet(delay);
    }
}
