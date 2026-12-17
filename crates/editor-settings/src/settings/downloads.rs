use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
};
use web_time::Instant;

use editor_core::{delivery::Delivery, runtime};
use editor_speech::{
    MODELS, Model, ModelId,
    download::{self, Capacity, DownloadError, Source},
};
use editor_ui::carved::download::{Shown, Stage, Turn};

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

impl Status {
    pub(super) fn stage(&self, selected: bool) -> Result<Stage, &str> {
        match self {
            Self::Available => Ok(Stage::Offered),
            Self::Downloading(percent) => Ok(Stage::Arriving(*percent)),
            Self::Downloaded if selected => Ok(Stage::InUse),
            Self::Downloaded => Ok(Stage::Ready),
            Self::Failed(message) => Err(message),
        }
    }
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turning {
    pub changed: bool,
    pub running: bool,
}

pub(super) struct Downloads {
    inventory: OnceCell<Inventory>,
    updates: Delivery<Update>,
    states: HashMap<ModelId, Status>,
    turns: HashMap<ModelId, Turn>,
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
            turns: HashMap::new(),
            tasks: Vec::new(),
        }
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

    pub(super) fn shown(&self, id: ModelId, stage: Stage) -> Shown {
        self.turns
            .get(&id)
            .map_or_else(|| Shown::resting(stage), Turn::shown)
    }

    pub(super) fn turn(&mut self, now: Instant, reduced: bool) -> Turning {
        let mut turning = Turning::default();
        for model in MODELS {
            match self.status(model.id).stage(false) {
                Ok(stage) => {
                    let turn = self
                        .turns
                        .entry(model.id)
                        .or_insert_with(|| Turn::resting(stage));
                    turning.changed |= turn.step(stage, now, reduced);
                    turning.running |= turn.running();
                }
                Err(_) => {
                    self.turns.remove(&model.id);
                }
            }
        }
        turning
    }

    pub(super) fn rest(&mut self) {
        self.turns.clear();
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
