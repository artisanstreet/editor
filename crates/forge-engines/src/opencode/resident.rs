use super::decoder::Decoder;
use super::{AgentsDir, Api};
use crate::process::EngineProcess;
pub(super) use crate::resident::{
    Handover, Heard, Launched, Leaving, Pool, Stay, hand_over, settled_statuses,
};
use crate::{EngineEvent, Lodging, Residency, ResidentNews};
use artisan_api::{EngineId, Status, ThreadId};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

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
    pub(super) launched: Launched,
    pub(super) heard: Vec<EngineEvent>,
}

fn heard(decoder: &Decoder) -> Heard {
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

pub(super) async fn claim(thread: &ThreadId) -> Option<Held> {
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
                    hand_over(EngineId::OpenCode, reply, held);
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
    if !POOL.forget(&thread, lodging) {
        match (leaving, claims.recv().await) {
            (Leaving::Settled, Some(reply)) => {
                held.live
                    .server
                    .note("a new run takes over the parked OpenCode session as it settled");
                hand_over(EngineId::OpenCode, reply, held);
                return;
            }
            (Leaving::Exited | Leaving::Broken | Leaving::Released, Some(reply)) => {
                if reply.send(Handover::Gone).is_err() {
                    tracing::debug!(%thread, "the run that claimed the closing OpenCode session stopped waiting");
                }
            }
            (_, None) => {}
        }
    }
    let settled = close(&thread, &mut held, leaving).await;
    residency.tell(ResidentNews::Closed {
        thread,
        lodging,
        carried,
        settled,
    });
}

async fn close(thread: &ThreadId, held: &mut Held, leaving: Leaving) -> Vec<(String, Status)> {
    match leaving {
        Leaving::Exited => held.live.server.finish().await,
        Leaving::Settled | Leaving::Broken | Leaving::Released => {
            held.live.server.kill().await;
            held.live.server.finish().await;
        }
    }
    let heard = std::mem::take(&mut held.heard);
    let finished = held.live.decoder.finish();
    let settled = settled_statuses(heard.into_iter().chain(finished));
    tracing::info!(%thread, ?leaving, settled = settled.len(), "the parked OpenCode session closed");
    settled
}
