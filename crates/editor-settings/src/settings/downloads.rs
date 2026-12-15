use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
};

use editor_core::{delivery::Delivery, runtime};
use editor_speech::{
    MODELS, Model, ModelId,
    download::{self, Capacity, DownloadError, Source},
};

enum Update {
    Progress(ModelId, u64),
    Finished(ModelId, Result<(), DownloadError>),
}

pub(super) enum Status {
    Available,
    Downloading(u64),
    Downloaded,
    Failed(String),
}

struct Inventory {
    capacity: Capacity,
    installed: HashSet<ModelId>,
}

impl Inventory {
    fn read() -> Self {
        let capacity = Capacity::probe().unwrap_or_else(|error| {
            tracing::warn!(?error, "Unable to check speech model capacity");
            Capacity::default()
        });
        let installed = MODELS
            .into_iter()
            .filter_map(|model| match download::installed(model) {
                Ok(true) => Some(model.id),
                Ok(false) => None,
                Err(error) => {
                    tracing::warn!(?error,model=?model.id,"Unable to inspect speech model");
                    None
                }
            })
            .collect();
        Self {
            capacity,
            installed,
        }
    }
}

pub(super) struct Downloads {
    inventory: OnceCell<Inventory>,
    updates: Delivery<Update>,
    states: HashMap<ModelId, Status>,
    tasks: Vec<runtime::AbortOnDropHandle<()>>,
}

impl Downloads {
    pub(super) fn new(wake: aqua::mailbox::Sender<()>) -> Self {
        Self {
            inventory: OnceCell::new(),
            updates: Delivery::with_wake(
                NonZeroUsize::new(16).expect("invariant: speech update capacity is positive"),
                wake,
            ),
            states: HashMap::new(),
            tasks: Vec::new(),
        }
    }

    #[cfg(all(windows, feature = "test-support"))]
    pub(super) fn stage_model(&mut self, id: ModelId) {
        self.states.insert(id, Status::Downloaded);
    }

    pub(super) fn invalidate(&mut self) {
        self.inventory.take();
    }

    pub(super) fn eligible(&self, model: &Model) -> bool {
        let inventory = self.inventory.get_or_init(Inventory::read);
        inventory
            .capacity
            .fits(*model, inventory.installed.contains(&model.id))
            || matches!(
                self.states.get(&model.id),
                Some(Status::Downloading(_) | Status::Downloaded | Status::Failed(_))
            )
    }

    pub(super) fn status(&self, id: ModelId) -> &Status {
        if self
            .inventory
            .get_or_init(Inventory::read)
            .installed
            .contains(&id)
        {
            &Status::Downloaded
        } else {
            self.states.get(&id).unwrap_or(&Status::Available)
        }
    }

    pub(super) fn start(&mut self, id: ModelId, source: Source) -> bool {
        let model = MODELS
            .into_iter()
            .find(|model| model.id == id)
            .expect("invariant: a speech download belongs to the catalog");
        if !self.eligible(&model)
            || matches!(self.status(id), Status::Downloading(_) | Status::Downloaded)
        {
            return false;
        }
        self.states.insert(id, Status::Downloading(0));
        let send = self.updates.sender();
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = download::install(model, source, |percent| {
                        send.offer(Update::Progress(id, percent))
                    })
                    .await;
                    send.offer(Update::Finished(id, result)).await;
                },
            )));
        true
    }

    pub(super) fn drain(&mut self) -> bool {
        let updates = self.updates.drain();
        let changed = !updates.is_empty();
        for update in updates {
            match update {
                Update::Progress(id, percent) => {
                    self.states.insert(id, Status::Downloading(percent));
                }
                Update::Finished(id, result) => {
                    self.invalidate();
                    match result {
                        Ok(()) => {
                            self.states.remove(&id);
                        }
                        Err(error) => {
                            tracing::warn!(?id, ?error, "Speech download failed");
                            self.states.insert(id, Status::Failed(error.to_string()));
                        }
                    }
                }
            }
        }
        changed
    }
}
