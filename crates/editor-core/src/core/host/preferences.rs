use super::{HostCompletion, HostData, HostMessage};
use crate::core::runtime::AbortOnDropHandle;
use artisan_api::{EngineConfig, EngineId};
use std::collections::VecDeque;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::core) struct Choice {
    engine: EngineId,
    model: String,
}
#[derive(Default)]
enum Writer {
    #[default]
    Idle,
    Writing {
        _task: AbortOnDropHandle<()>,
    },
    Failed(crate::core::Problem),
}

#[derive(Default)]
pub(super) struct Preferences {
    pending: VecDeque<(Choice, EngineConfig)>,
    saved: Vec<EngineConfig>,
    writer: Writer,
    generation: u64,
}

impl HostData {
    pub(in crate::core) fn take_choices(&mut self) -> Vec<EngineConfig> {
        std::mem::take(&mut self.preferences.saved)
    }

    pub fn remember_model_config(&mut self, config: EngineConfig) {
        let Some(model) = config.model.clone() else {
            return;
        };
        let choice = Choice {
            engine: config.engine,
            model,
        };
        self.preferences.pending.retain(|(key, _)| key != &choice);
        self.preferences.pending.push_back((choice, config));
        self.retry_preferences();
    }
    pub fn pending_harness_config(&self, engine: EngineId) -> Option<&EngineConfig> {
        self.preferences
            .pending
            .iter()
            .rev()
            .map(|(_, config)| config)
            .find(|config| config.engine == engine)
    }
    pub const fn preference_failure(&self) -> Option<&crate::core::Problem> {
        match &self.preferences.writer {
            Writer::Failed(error) => Some(error),
            Writer::Idle | Writer::Writing { .. } => None,
        }
    }
    pub fn retry_preferences(&mut self) {
        if matches!(self.preferences.writer, Writer::Failed(_)) {
            self.preferences.writer = Writer::Idle;
            self.pending_events.changed(super::HostChange::Preferences);
        }
        self.pump_preferences();
    }
    fn pump_preferences(&mut self) {
        if !matches!(self.preferences.writer, Writer::Idle) {
            return;
        }
        let Some((choice, config)) = self.preferences.pending.front().cloned() else {
            return;
        };
        self.preferences.generation = self.preferences.generation.wrapping_add(1);
        let generation = self.preferences.generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.set_model_config(&config).await.map(drop);
            sender
                .offer(HostCompletion::Preference(
                    generation, choice, config, result,
                ))
                .await;
        });
        self.preferences.writer = Writer::Writing {
            _task: AbortOnDropHandle::new(task),
        };
    }
    pub(super) fn finish_preference(
        &mut self,
        generation: u64,
        choice: Choice,
        config: EngineConfig,
        result: Result<(), crate::core::client::CallError>,
    ) -> bool {
        if self.preferences.generation != generation {
            return false;
        }
        if let Err(error) = result {
            tracing::warn!(host = %self.id, ?choice, "Forge didn't remember the picker choice: {}", ::diagnostics::chain(&error));
            self.preferences.writer = Writer::Failed(crate::core::Problem::calling_forge(
                "Couldn't save the model choice.",
                &error,
            ));
            return true;
        }
        self.preferences.writer = Writer::Idle;
        self.preferences.saved.push(config.clone());
        if self.preferences.pending.front() == Some(&(choice, config)) {
            self.preferences.pending.pop_front();
        }
        self.pump_preferences();
        false
    }
}
