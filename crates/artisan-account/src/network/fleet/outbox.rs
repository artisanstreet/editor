use super::{Fleet, FleetError, Preferences, Update};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const POLL: Duration = Duration::from_secs(30);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const SLOWEST_RETRY: Duration = Duration::from_secs(60);
const MOST_DOUBLINGS: u32 = 6;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(from = "Option<Update>", into = "Option<Update>")]
enum Pending {
    #[default]
    Nothing,
    Together(Update),
    Apart(Update),
}

impl From<Option<Update>> for Pending {
    fn from(saved: Option<Update>) -> Self {
        match saved {
            Some(update) if !update.preferences.is_empty() => Self::Together(update),
            Some(_) | None => Self::Nothing,
        }
    }
}

impl From<Pending> for Option<Update> {
    fn from(pending: Pending) -> Self {
        match pending {
            Pending::Nothing => None,
            Pending::Together(update) | Pending::Apart(update) => Some(update),
        }
    }
}

impl Pending {
    const fn update(&self) -> Option<&Update> {
        match self {
            Self::Nothing => None,
            Self::Together(update) | Self::Apart(update) => Some(update),
        }
    }

    fn with(self, changes: Preferences, initialize: bool) -> Self {
        match self {
            Self::Nothing => Self::Together(Update {
                initialize,
                preferences: changes,
            }),
            Self::Together(mut update) => {
                update.preferences.extend(changes);
                Self::Together(update)
            }
            Self::Apart(mut update) => {
                update.preferences.extend(changes);
                Self::Apart(update)
            }
        }
    }

    fn accepted(self, sent: &Update, state: &Fleet) -> Self {
        match self {
            Self::Nothing => Self::Nothing,
            Self::Together(update) => remaining(update, sent).map_or(Self::Nothing, Self::Together),
            Self::Apart(update) => {
                let first_setup_kept = !sent.initialize
                    || (state.revision == 1 && state.preferences == sent.preferences);
                if first_setup_kept {
                    remaining(update, sent).map_or(Self::Nothing, Self::Apart)
                } else {
                    tracing::info!(
                        revision = state.revision,
                        dropped = update.preferences.0.len(),
                        "another computer set this account up first, dropping this computer's first setup"
                    );
                    Self::Nothing
                }
            }
        }
    }
}

fn remaining(mut update: Update, sent: &Update) -> Option<Update> {
    update.preferences.acknowledge(&sent.preferences);
    update.initialize = false;
    (!update.preferences.is_empty()).then_some(update)
}

fn backoff(failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(MOST_DOUBLINGS);
    (FIRST_RETRY * 2_u32.pow(doublings)).min(SLOWEST_RETRY)
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Outbox {
    #[serde(default)]
    pending: Pending,
    #[serde(default)]
    refused: Preferences,
    #[serde(skip)]
    failures: u32,
}

impl Outbox {
    #[must_use]
    pub const fn publishing(&self) -> bool {
        self.pending.update().is_some()
    }

    pub fn overlay(&self, preferences: &mut Preferences) {
        preferences.extend(self.refused.clone());
        if let Some(update) = self.pending.update() {
            preferences.extend(update.preferences.clone());
        }
    }

    fn effective_value<'a>(&'a self, fleet: Option<&'a Fleet>, key: &str) -> Option<&'a String> {
        self.pending
            .update()
            .and_then(|update| update.preferences.0.get(key))
            .or_else(|| self.refused.0.get(key))
            .or_else(|| fleet.and_then(|state| state.preferences.0.get(key)))
    }

    #[must_use]
    pub fn matches(&self, fleet: Option<&Fleet>, key: &str, value: &serde_json::Value) -> bool {
        self.effective_value(fleet, key).is_some_and(|current| {
            let encoded = value.to_string();
            current == &encoded
        })
    }

    pub fn retain_changes(&self, fleet: Option<&Fleet>, edits: &mut Preferences) {
        edits
            .0
            .retain(|key, value| self.effective_value(fleet, key) != Some(value));
    }

    #[must_use]
    pub fn editor_values(&self, fleet: &Fleet) -> Vec<(&'static str, serde_json::Value)> {
        use artisan_api::SettingOwner;
        static KEYS: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
            let mut keys = artisan_api::SETTINGS
                .iter()
                .filter(|decl| decl.owner == SettingOwner::Editor)
                .map(|decl| decl.key)
                .collect::<Vec<_>>();
            keys.sort_unstable();
            keys
        });
        let mut values = Vec::with_capacity(fleet.preferences.0.len().min(KEYS.len()));
        for &key in KEYS.iter() {
            if let Some(encoded) = self.effective_value(Some(fleet), key)
                && let Some(value) = super::decode(key, encoded, SettingOwner::Editor)
            {
                values.push((key, value));
            }
        }
        values
    }

    pub fn queue(&mut self, mut changes: Preferences, initialize: bool) {
        changes.acknowledge(&self.refused);
        self.refused.0.retain(|key, _| !changes.0.contains_key(key));
        if !changes.is_empty() {
            self.pending = std::mem::take(&mut self.pending).with(changes, initialize);
        }
    }

    #[must_use]
    pub fn next_write(&self) -> Option<Update> {
        match &self.pending {
            Pending::Nothing => None,
            Pending::Together(update) => Some(update.clone()),
            Pending::Apart(update) => Some(Update {
                initialize: update.initialize,
                preferences: Preferences(
                    update
                        .preferences
                        .0
                        .iter()
                        .take(1)
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                ),
            }),
        }
    }

    pub fn settle(
        &mut self,
        sent: Option<&Update>,
        answer: &Result<Fleet, FleetError>,
    ) -> Duration {
        match (answer, sent) {
            (Ok(state), Some(sent)) => {
                self.failures = 0;
                self.pending = std::mem::take(&mut self.pending).accepted(sent, state);
                self.rest()
            }
            (Ok(_), None) => {
                self.failures = 0;
                self.rest()
            }
            (Err(FleetError::Refused(_)), Some(sent)) => {
                self.failures = 0;
                self.refuse(sent);
                self.rest()
            }
            (Err(FleetError::Refused(_)), None)
            | (Err(FleetError::Unauthorized(_)), Some(_) | None) => SLOWEST_RETRY,
            (Err(FleetError::Unavailable(_)), Some(_) | None) => {
                self.failures = self.failures.saturating_add(1);
                backoff(self.failures)
            }
        }
    }

    const fn rest(&self) -> Duration {
        if self.publishing() {
            Duration::ZERO
        } else {
            POLL
        }
    }

    fn refuse(&mut self, sent: &Update) {
        let mut entries = sent.preferences.0.iter();
        match (entries.next(), entries.next()) {
            (Some(_), Some(_)) => {
                let keys: Vec<&str> = sent.preferences.0.keys().map(String::as_str).collect();
                tracing::warn!(
                    ?keys,
                    "Core refused fleet settings, sending them one at a time"
                );
                self.pending = match std::mem::take(&mut self.pending) {
                    Pending::Nothing => Pending::Nothing,
                    Pending::Together(update) | Pending::Apart(update) => Pending::Apart(update),
                };
            }
            (Some((key, value)), None) => {
                self.pending = match std::mem::take(&mut self.pending) {
                    Pending::Nothing => Pending::Nothing,
                    Pending::Together(update) => self
                        .keep_local(update, key, value)
                        .map_or(Pending::Nothing, Pending::Together),
                    Pending::Apart(update) => self
                        .keep_local(update, key, value)
                        .map_or(Pending::Nothing, Pending::Apart),
                };
            }
            (None, Some(_) | None) => {
                unreachable!("invariant: a fleet write carries at least one setting")
            }
        }
    }

    fn keep_local(&mut self, mut update: Update, key: &str, value: &str) -> Option<Update> {
        if update.preferences.0.get(key).map(String::as_str) == Some(value) {
            update.preferences.0.remove(key);
            self.refused.0.insert(key.to_owned(), value.to_owned());
            tracing::warn!(
                key,
                "Core refused a fleet setting, keeping it on this computer until it changes"
            );
        }
        (!update.preferences.is_empty()).then_some(update)
    }
}
