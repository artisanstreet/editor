use super::decoder::Decoder;
use super::{AgentsDir, Api};
use crate::process::EngineProcess;
pub(super) use crate::resident::{
    Change, Claim, Departure, Handover, Heard, Leaving, Opening, Pool, RECOVERY_PROMPT, Stay,
    Tenancy, hand_over, outlasts, settled_statuses,
};
use crate::{EngineEvent, Lodging, Residency, ResidentNews};
use artisan_api::{EngineId, ThreadId};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

static POOL: LazyLock<Pool<Held>> = LazyLock::new(|| Pool::new(EngineId::OpenCode));

pub(super) struct Live {
    pub(super) server: EngineProcess,
    pub(super) api: Api,
    pub(super) events: mpsc::Receiver<String>,
    pub(super) _agents: AgentsDir,
    pub(super) session: String,
    pub(super) decoder: Decoder,
}

pub(super) struct Held {
    pub(super) live: Live,
    pub(super) tenancy: Tenancy,
    pub(super) heard: Vec<EngineEvent>,
}

pub(super) fn heard(decoder: &Decoder) -> Heard {
    Heard {
        turn_active: decoder.turn_open(),
        background: decoder.has_background_work(),
    }
}

pub(super) fn park(
    thread: ThreadId,
    lodging: Lodging,
    held: Held,
    grace: Duration,
    residency: &Residency,
) {
    let claimed = POOL.lodge(thread.clone(), lodging);
    residency.lodge(keep(
        thread,
        lodging,
        held,
        claimed,
        grace,
        residency.clone(),
    ));
}

pub(super) async fn claim(thread: &ThreadId) -> Claim<Held> {
    POOL.claim(thread).await
}

pub(super) fn release(thread: &ThreadId, lodging: Lodging) {
    POOL.forget(thread, lodging);
}

pub(super) fn lodges(thread: &ThreadId, lodging: Lodging) -> bool {
    POOL.lodges(thread, lodging)
}

async fn keep(
    thread: ThreadId,
    lodging: Lodging,
    mut held: Held,
    mut claims: mpsc::Receiver<oneshot::Sender<Handover<Held>>>,
    grace: Duration,
    residency: Residency,
) {
    let carried = held.live.decoder.live_keys();
    let mut stay = Stay::Working.after(heard(&held.live.decoder));
    let mut settle: Option<std::pin::Pin<Box<tokio::time::Sleep>>> =
        (stay == Stay::Settling).then(|| Box::pin(tokio::time::sleep(grace)));
    held.live.server.note(&format!(
        "parked for background work ({})",
        held.live.decoder.background_summary()
    ));
    let leaving = loop {
        tokio::select! {
            biased;
            claim = claims.recv() => match claim {
                Some(reply) => {
                    held.live.server.note("a new run takes over the parked OpenCode session");
                    hand_over(EngineId::OpenCode, reply, Handover::Held(Box::new(held)));
                    return;
                }
                None => break Leaving::Released,
            },
            () = residency.closing().cancelled() => break Leaving::Released,
            event = held.live.events.recv() => {
                let Some(data) = event else {
                    break Leaving::Exited;
                };
                match held.live.decoder.feed(&data) {
                    Ok(events) => held.heard.extend(events),
                    Err(error) => {
                        let error: &dyn std::error::Error = &error;
                        tracing::warn!(%thread, error, "the parked OpenCode session emitted a broken event");
                        break Leaving::Broken;
                    }
                }
                let next = stay.after(heard(&held.live.decoder));
                match (stay, next) {
                    (Stay::Woken, _) | (Stay::Settling, Stay::Settling) => {}
                    (_, Stay::Woken) => {
                        settle = None;
                        held.live.server.note("OpenCode started a turn of its own; asking Forge for a run");
                        residency.tell(ResidentNews::Woke {
                            engine: EngineId::OpenCode,
                            thread: thread.clone(),
                            lodging,
                        });
                    }
                    (_, Stay::Settling) => settle = Some(Box::pin(tokio::time::sleep(grace))),
                    (_, Stay::Working) => settle = None,
                }
                stay = next;
            }
            line = held.live.server.next_line() => match line {
                Ok(Some(line)) => {
                    tracing::debug!(target: "engine_stdout", bytes = line.len(), "parked OpenCode wrote to stdout");
                }
                Ok(None) => break Leaving::Exited,
                Err(error) => {
                    let error: &dyn std::error::Error = &error;
                    tracing::warn!(%thread, error, "reading the parked OpenCode server failed");
                    break Leaving::Exited;
                }
            },
            () = async {
                match settle.as_mut() {
                    Some(countdown) => countdown.await,
                    None => std::future::pending().await,
                }
            }, if settle.is_some() => break Leaving::Settled,
        }
    };
    let departure = Departure {
        leaving,
        owed: leaving.owes(stay),
    };
    let closing = residency.closing();
    let departed = depart(&thread, lodging, held, departure, &mut claims, closing).await;
    let Some(held) = departed else {
        return;
    };
    let settled = settled_statuses(held.heard);
    residency.tell(ResidentNews::Closed {
        thread,
        lodging,
        carried,
        settled,
    });
}

async fn depart(
    thread: &ThreadId,
    lodging: Lodging,
    mut held: Held,
    Departure { leaving, owed }: Departure,
    claims: &mut mpsc::Receiver<oneshot::Sender<Handover<Held>>>,
    closing: &CancellationToken,
) -> Option<Held> {
    if matches!(leaving, Leaving::Exited | Leaving::Broken) {
        close(thread, &mut held, leaving).await;
    }
    let claim = POOL
        .last_claim(thread, lodging, owed, closing, claims)
        .await;
    match (leaving, claim) {
        (Leaving::Settled, Some(reply)) => {
            held.live
                .server
                .note("a new run takes over the parked OpenCode session as it settled");
            hand_over(EngineId::OpenCode, reply, Handover::Held(Box::new(held)));
            None
        }
        (Leaving::Exited | Leaving::Broken, Some(reply)) => {
            hand_over(EngineId::OpenCode, reply, Handover::Lost(Box::new(held)));
            None
        }
        (Leaving::Released, Some(reply)) => {
            hand_over(EngineId::OpenCode, reply, Handover::Gone);
            close(thread, &mut held, leaving).await;
            Some(held)
        }
        (Leaving::Settled | Leaving::Released, None) => {
            close(thread, &mut held, leaving).await;
            Some(held)
        }
        (Leaving::Exited | Leaving::Broken, None) => Some(held),
    }
}

async fn close(thread: &ThreadId, held: &mut Held, leaving: Leaving) {
    held.live.server.kill().await;
    held.live.server.finish().await;
    let finished = held.live.decoder.finish();
    held.heard.extend(finished);
    tracing::info!(%thread, ?leaving, "the parked OpenCode session closed");
}
