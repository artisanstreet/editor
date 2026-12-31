use crate::{EngineEvent, Launch, Lodging, Turn};
use artisan_api::{EngineConfig, EngineId, Status, ThreadId};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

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
    Lost(Box<H>),
    Gone,
}

pub(crate) enum Claim<H> {
    Held(Box<H>),
    Lost(Box<H>),
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opening {
    Prompt,
    Woken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Binary,
    Home,
    Folder,
    Session,
    Config,
    SubagentLimit,
    Arguments,
    Environment,
    ArtisanServers,
    McpServers,
    ReadableFolders,
}

impl Change {
    const fn strands_a_running_session(self) -> bool {
        match self {
            Self::Home | Self::Folder | Self::Session => true,
            Self::Binary
            | Self::Config
            | Self::SubagentLimit
            | Self::Arguments
            | Self::Environment
            | Self::ArtisanServers
            | Self::McpServers
            | Self::ReadableFolders => false,
        }
    }
}

#[must_use]
pub(crate) fn outlasts(changes: &[Change], opening: Opening, heard: Heard) -> bool {
    match opening {
        Opening::Woken => true,
        Opening::Prompt if heard.turn_active || heard.background => !changes
            .iter()
            .any(|change| change.strands_a_running_session()),
        Opening::Prompt => changes.is_empty(),
    }
}

pub(crate) const RECOVERY_PROMPT: &str = "Your session ended unexpectedly while it worked in the \
    background, so Artisan resumed it. Background work it was still running has stopped and its \
    results will not arrive. Continue from where you left off; check the current state before \
    repeating anything that may already have finished.";

#[derive(Clone, Debug)]
struct Launched {
    binary: PathBuf,
    home: PathBuf,
    cwd: PathBuf,
    config: EngineConfig,
    launch: Launch,
}

impl Launched {
    fn of(turn: &Turn) -> Self {
        Self {
            binary: turn.binary.clone(),
            home: turn.home.clone(),
            cwd: turn.cwd.clone(),
            config: turn.config.clone(),
            launch: turn.launch.clone(),
        }
    }

    fn changes(&self, now: &Self) -> Vec<Change> {
        [
            (Change::Binary, self.binary != now.binary),
            (Change::Home, self.home != now.home),
            (Change::Folder, self.cwd != now.cwd),
            (Change::Config, self.config != now.config),
            (
                Change::SubagentLimit,
                self.launch.subagent_limit != now.launch.subagent_limit,
            ),
            (Change::Arguments, self.launch.args != now.launch.args),
            (Change::Environment, self.launch.env != now.launch.env),
            (
                Change::ArtisanServers,
                self.launch.gateway_mcp != now.launch.gateway_mcp,
            ),
            (
                Change::McpServers,
                self.launch.mcp_servers != now.launch.mcp_servers,
            ),
            (
                Change::ReadableFolders,
                self.launch.readable != now.launch.readable,
            ),
        ]
        .into_iter()
        .filter_map(|(change, differs)| differs.then_some(change))
        .collect()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Tenancy {
    launched: Launched,
    pub(crate) applied: EngineConfig,
}

impl Tenancy {
    pub(crate) fn of(turn: &Turn) -> Self {
        Self {
            launched: Launched::of(turn),
            applied: turn.config.clone(),
        }
    }

    pub(crate) fn changes(&self, turn: &Turn) -> Vec<Change> {
        self.launched.changes(&Launched::of(turn))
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

impl Leaving {
    pub(crate) const fn owes(self, stay: Stay) -> Owed {
        match (self, stay) {
            (Self::Exited | Self::Broken, Stay::Woken) => Owed::ARun,
            (Self::Exited | Self::Broken, Stay::Working | Stay::Settling)
            | (Self::Settled | Self::Released, _) => Owed::Nothing,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Departure {
    pub(crate) leaving: Leaving,
    pub(crate) owed: Owed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owed {
    ARun,
    Nothing,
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

    pub(crate) async fn claim(&self, thread: &ThreadId) -> Claim<H> {
        let Some(room) = self.lock().remove(thread) else {
            return Claim::Absent;
        };
        let (reply, answer) = oneshot::channel();
        if room.claims.send(reply).await.is_err() {
            return Claim::Absent;
        }
        match answer.await.unwrap_or_else(|_| {
            unreachable!(
                "invariant: the parked {} session of thread {thread} answers every claim it receives",
                self.engine
            )
        }) {
            Handover::Held(held) => Claim::Held(held),
            Handover::Lost(held) => Claim::Lost(held),
            Handover::Gone => Claim::Absent,
        }
    }

    pub(crate) async fn last_claim(
        &self,
        thread: &ThreadId,
        lodging: Lodging,
        owed: Owed,
        closing: &CancellationToken,
        claims: &mut mpsc::Receiver<oneshot::Sender<Handover<H>>>,
    ) -> Option<oneshot::Sender<Handover<H>>> {
        if owed == Owed::ARun {
            tokio::select! {
                biased;
                claim = claims.recv() => return claim,
                () = closing.cancelled() => {}
            }
        }
        if self.forget(thread, lodging) {
            None
        } else {
            claims.recv().await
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

pub(crate) fn hand_over<H>(
    engine: EngineId,
    reply: oneshot::Sender<Handover<H>>,
    handover: Handover<H>,
) {
    if reply.send(handover).is_err() {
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
            | EngineEvent::Superseded { .. }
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

#[cfg(test)]
#[path = "../tests/resident/unit.rs"]
mod tests;
