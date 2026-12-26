use super::{Account, AccountPhase, Message, SessionEnd};
use crate::core::runtime::{AbortOnDropHandle, runtime};
use artisan_account::network::{NetworkError, machine_label::MachineLabel};
use std::collections::HashMap;

struct Rename {
    generation: u64,
    _task: AbortOnDropHandle<()>,
}

#[derive(Default)]
pub(super) struct Renames {
    generation: u64,
    waiting: HashMap<String, Rename>,
}

impl Renames {
    pub(super) fn clear(&mut self) {
        self.waiting.clear();
    }

    fn finish(&mut self, machine: &str, generation: u64) -> bool {
        let current = self
            .waiting
            .get(machine)
            .is_some_and(|rename| rename.generation == generation);
        if current {
            self.waiting.remove(machine);
        }
        current
    }
}

#[derive(Debug, thiserror::Error)]
#[error("rename computer {machine}")]
struct RenameMachineError {
    machine: String,
    #[source]
    source: NetworkError,
}

impl Account {
    pub fn rename_machine(&mut self, machine: String, label: MachineLabel) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.last_error = None;
        self.renames.generation += 1;
        let generation = self.renames.generation;
        let (http, sender) = (self.http.clone(), self.delivery.sender());
        let id = machine.clone();
        let task = runtime().spawn(async move {
            let result = http.rename_machine(&session, &id, &label).await;
            sender.offer(Message::Renamed(generation, id, result)).await;
        });
        self.renames.waiting.insert(
            machine,
            Rename {
                generation,
                _task: AbortOnDropHandle::new(task),
            },
        );
        self.changed();
    }

    pub(super) fn renamed(
        &mut self,
        generation: u64,
        machine: String,
        result: Result<String, NetworkError>,
    ) {
        if !self.renames.finish(&machine, generation) {
            return;
        }
        match result {
            Ok(label) => {
                if let AccountPhase::Authenticated { profile, .. } = &mut self.phase
                    && let Some(entry) = profile
                        .machines
                        .iter_mut()
                        .find(|entry| entry.id == machine)
                {
                    entry.label = label;
                }
                self.changed();
                self.refresh();
            }
            Err(error) if let Some(ended) = SessionEnd::of(&error) => {
                self.clear_session(Some(ended));
            }
            Err(source) => self.report(
                "Couldn't rename this computer.",
                &RenameMachineError { machine, source },
            ),
        }
    }
}
