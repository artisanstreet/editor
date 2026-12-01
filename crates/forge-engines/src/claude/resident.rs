use super::{ClaudeDecoder, EXIT_GRACE, InputGrace, counted_down};
use crate::process::EngineProcess;
use crate::{EngineEvent, Launch, Residency, ResidentNews, Turn};
use artisan_api::{EngineConfig, Status, ThreadId};
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use tokio::sync::{mpsc, oneshot};

static RESIDENTS: LazyLock<Mutex<HashMap<ThreadId, Lodging>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_LODGING: AtomicU64 = AtomicU64::new(0);

struct Lodging {
    number: u64,
    claims: mpsc::Sender<oneshot::Sender<Handover>>,
}

enum Handover {
    Held(Box<Held>),
    Gone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Launched {
    binary: PathBuf,
    home: PathBuf,
    cwd: PathBuf,
    config: EngineConfig,
    launch: Launch,
}

impl Launched {
    pub(super) fn of(turn: &Turn) -> Self {
        Self {
            binary: turn.binary.clone(),
            home: turn.home.clone(),
            cwd: turn.cwd.clone(),
            config: turn.config.clone(),
            launch: turn.launch.clone(),
        }
    }
}

pub(super) struct Held {
    pub(super) engine: EngineProcess,
    pub(super) decoder: ClaudeDecoder,
    pub(super) launched: Launched,
    pub(super) heard: Vec<EngineEvent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stay {
    Working,
    Settling,
    Woken,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Heard {
    pub in_turn: bool,
    pub replied: bool,
    pub background: bool,
}

impl Heard {
    fn of(decoder: &ClaudeDecoder) -> Self {
        Self {
            in_turn: decoder.in_turn(),
            replied: decoder.result_arrived(),
            background: decoder.background_running(),
        }
    }
}

impl Stay {
    #[must_use]
    pub(super) const fn after(self, heard: Heard) -> Self {
        match (self, heard) {
            (Self::Woken, _) | (_, Heard { in_turn: true, .. } | Heard { replied: true, .. }) => {
                Self::Woken
            }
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
enum Leaving {
    Settled,
    Exited,
    Broken,
    Released,
}

pub(super) fn park(thread: ThreadId, held: Held, grace: Arc<dyn InputGrace>, residency: Residency) {
    let number = NEXT_LODGING.fetch_add(1, Ordering::Relaxed);
    let (claims, claimed) = mpsc::channel(1);
    let previous = residents().insert(thread.clone(), Lodging { number, claims });
    assert!(
        previous.is_none(),
        "invariant: thread {thread} parks one Claude session at a time"
    );
    tokio::spawn(keep(thread, number, held, claimed, grace, residency));
}

pub(super) async fn claim(thread: &ThreadId) -> Option<Held> {
    let lodging = residents().remove(thread)?;
    let (reply, answer) = oneshot::channel();
    if lodging.claims.send(reply).await.is_err() {
        return None;
    }
    match answer.await.unwrap_or_else(|_| {
        unreachable!(
            "invariant: the parked session of thread {thread} answers every claim it receives"
        )
    }) {
        Handover::Held(held) => Some(*held),
        Handover::Gone => None,
    }
}

pub(super) fn release(thread: &ThreadId) {
    residents().remove(thread);
}

fn residents() -> std::sync::MutexGuard<'static, HashMap<ThreadId, Lodging>> {
    RESIDENTS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn forget(thread: &ThreadId, number: u64) -> bool {
    let mut residents = residents();
    match residents.get(thread) {
        Some(lodging) if lodging.number == number => {
            residents.remove(thread);
            true
        }
        Some(_) | None => false,
    }
}

async fn keep(
    thread: ThreadId,
    number: u64,
    mut held: Held,
    mut claims: mpsc::Receiver<oneshot::Sender<Handover>>,
    grace: Arc<dyn InputGrace>,
    residency: Residency,
) {
    let mut stay = Stay::Working.after(Heard::of(&held.decoder));
    let mut settle: Option<BoxFuture<'static, ()>> =
        (stay == Stay::Settling).then(|| grace.countdown());
    held.engine.note(&format!(
        "parked for background work ({})",
        held.decoder.background_summary()
    ));
    let leaving = loop {
        tokio::select! {
            biased;
            claim = claims.recv() => match claim {
                Some(reply) => {
                    held.engine.note("a new run takes over the parked session");
                    hand_over(reply, held);
                    return;
                }
                None => break Leaving::Released,
            },
            line = held.engine.next_line() => {
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => break Leaving::Exited,
                    Err(error) => {
                        let error: &dyn std::error::Error = &error;
                        tracing::warn!(%thread, error, "reading the parked Claude session failed");
                        break Leaving::Exited;
                    }
                };
                match held.decoder.feed(&line) {
                    Ok(events) => held.heard.extend(events),
                    Err(error) => {
                        let error: &dyn std::error::Error = &error;
                        tracing::warn!(%thread, error, "the parked Claude session wrote a broken frame");
                        break Leaving::Broken;
                    }
                }
                for reply in held.decoder.take_replies() {
                    if let Err(error) = held.engine.send(&reply).await {
                        tracing::warn!(%thread, "answering the parked Claude session: {error:#}");
                    }
                }
                let next = stay.after(Heard::of(&held.decoder));
                match (stay, next) {
                    (Stay::Woken, _) | (Stay::Settling, Stay::Settling) => {}
                    (_, Stay::Woken) => {
                        settle = None;
                        held.engine.note("Claude started a turn of its own; asking Forge for a run");
                        residency.tell(ResidentNews::Woke { thread: thread.clone() });
                    }
                    (_, Stay::Settling) => settle = Some(grace.countdown()),
                    (_, Stay::Working) => settle = None,
                }
                stay = next;
            }
            () = counted_down(&mut settle), if settle.is_some() => break Leaving::Settled,
        }
    };
    if !forget(&thread, number) {
        match (leaving, claims.recv().await) {
            (Leaving::Settled, Some(reply)) => {
                held.engine
                    .note("a new run takes over the parked session as it settled");
                hand_over(reply, held);
                return;
            }
            (Leaving::Exited | Leaving::Broken | Leaving::Released, Some(reply)) => {
                if reply.send(Handover::Gone).is_err() {
                    tracing::debug!(%thread, "the run that claimed the closing session stopped waiting");
                }
            }
            (_, None) => {}
        }
    }
    let settled = close(&thread, &mut held, leaving, grace.length()).await;
    residency.tell(ResidentNews::Closed { thread, settled });
}

fn hand_over(reply: oneshot::Sender<Handover>, held: Held) {
    if reply.send(Handover::Held(Box::new(held))).is_err() {
        tracing::warn!(
            "the run that claimed the parked session stopped waiting; the session ends with it"
        );
    }
}

async fn close(
    thread: &ThreadId,
    held: &mut Held,
    leaving: Leaving,
    grace: std::time::Duration,
) -> Vec<(String, Status)> {
    match leaving {
        Leaving::Settled => {
            held.engine.close_stdin(&format!(
                "no background work for {}s ({})",
                grace.as_secs(),
                held.decoder.background_summary()
            ));
            if tokio::time::timeout(EXIT_GRACE, held.engine.finish())
                .await
                .is_err()
            {
                held.engine.kill().await;
            }
        }
        Leaving::Exited => held.engine.finish().await,
        Leaving::Broken | Leaving::Released => held.engine.kill().await,
    }
    let heard = std::mem::take(&mut held.heard);
    let finished = held.decoder.finish();
    let settled = settled_statuses(heard.into_iter().chain(finished));
    tracing::info!(%thread, ?leaving, settled = settled.len(), "the parked Claude session closed");
    settled
}

pub(super) fn settled_statuses(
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
