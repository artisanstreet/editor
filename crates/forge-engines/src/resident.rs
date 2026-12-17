use crate::{EngineEvent, Launch, Lodging, Turn};
use artisan_api::{EngineConfig, EngineId, Status, ThreadId};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use tokio::sync::{mpsc, oneshot};

pub(crate) struct Pool<H> {
    engine: EngineId,
    residents: Mutex<HashMap<ThreadId, Room<H>>>,
}

struct Room<H> {
    lodging: Lodging,
    claims: mpsc::Sender<oneshot::Sender<Handover<H>>>,
}

pub(crate) enum Handover<H> {
    Held(Box<H>),
    Gone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Launched {
    binary: PathBuf,
    home: PathBuf,
    cwd: PathBuf,
    config: EngineConfig,
    launch: Launch,
}

impl Launched {
    pub(crate) fn of(turn: &Turn) -> Self {
        Self {
            binary: turn.binary.clone(),
            home: turn.home.clone(),
            cwd: turn.cwd.clone(),
            config: turn.config.clone(),
            launch: turn.launch.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stay {
    Working,
    Settling,
    Woken,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Heard {
    pub turn_active: bool,
    pub background: bool,
}

impl Stay {
    #[must_use]
    pub(crate) const fn after(self, heard: Heard) -> Self {
        match (self, heard) {
            (Self::Woken, _)
            | (
                _,
                Heard {
                    turn_active: true, ..
                },
            ) => Self::Woken,
            (
                _,
                Heard {
                    background: true, ..
                },
            ) => Self::Working,
            (_, Heard { .. }) => Self::Settling,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leaving {
    Settled,
    Exited,
    Broken,
    Released,
}

impl<H: Send> Pool<H> {
    pub(crate) fn new(engine: EngineId) -> Self {
        Self {
            engine,
            residents: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn lodge(
        &self,
        thread: ThreadId,
        lodging: Lodging,
    ) -> mpsc::Receiver<oneshot::Sender<Handover<H>>> {
        let (claims, claimed) = mpsc::channel(1);
        match self.lock().entry(thread) {
            Entry::Occupied(parked) => unreachable!(
                "invariant: thread {} parks one {} session at a time",
                parked.key(),
                self.engine
            ),
            Entry::Vacant(free) => {
                free.insert(Room { lodging, claims });
            }
        }
        claimed
    }

    pub(crate) async fn claim(&self, thread: &ThreadId) -> Option<H> {
        let room = self.lock().remove(thread)?;
        let (reply, answer) = oneshot::channel();
        if room.claims.send(reply).await.is_err() {
            return None;
        }
        match answer.await.unwrap_or_else(|_| {
            unreachable!(
                "invariant: the parked {} session of thread {thread} answers every claim it receives",
                self.engine
            )
        }) {
            Handover::Held(held) => Some(*held),
            Handover::Gone => None,
        }
    }

    pub(crate) fn lodges(&self, thread: &ThreadId, lodging: Lodging) -> bool {
        self.lock()
            .get(thread)
            .is_some_and(|room| room.lodging == lodging)
    }

    pub(crate) fn forget(&self, thread: &ThreadId, lodging: Lodging) -> bool {
        let mut residents = self.lock();
        match residents.get(thread) {
            Some(room) if room.lodging == lodging => {
                residents.remove(thread);
                true
            }
            Some(_) | None => false,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, Room<H>>> {
        self.residents
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) fn hand_over<H>(engine: EngineId, reply: oneshot::Sender<Handover<H>>, held: H) {
    if reply.send(Handover::Held(Box::new(held))).is_err() {
        tracing::warn!(
            %engine,
            "the run that claimed the parked session stopped waiting; the session ends with it"
        );
    }
}

pub(crate) fn settled_statuses(
    events: impl IntoIterator<Item = EngineEvent>,
) -> Vec<(String, Status)> {
    let mut latest: Vec<(String, Status)> = Vec::new();
    for event in events {
        let (key, status) = match event {
            EngineEvent::Status { key, status } | EngineEvent::Item { key, status, .. } => {
                (key, status)
            }
            EngineEvent::Session { .. }
            | EngineEvent::SessionGone
            | EngineEvent::Model { .. }
            | EngineEvent::Title { .. }
            | EngineEvent::Image { .. }
            | EngineEvent::Live { .. }
            | EngineEvent::Usage(_)
            | EngineEvent::Commands(_)
            | EngineEvent::McpServers(_)
            | EngineEvent::InputAccepted { .. }
            | EngineEvent::Parked { .. } => continue,
        };
        match latest.iter_mut().find(|(seen, _)| *seen == key) {
            Some(entry) => entry.1 = status,
            None => latest.push((key, status)),
        }
    }
    latest.retain(|(_, status)| status.is_terminal());
    latest
}
