use super::{ClaudeDecoder, EXIT_GRACE, InputGrace, counted_down};
use crate::process::EngineProcess;
pub(super) use crate::resident::{
    Handover, Heard, Launched, Leaving, Pool, Stay, hand_over, settled_statuses,
};
use crate::{EngineEvent, Lodging, Residency, ResidentNews};
use artisan_api::{EngineId, Status, ThreadId};
use futures::future::BoxFuture;
use std::sync::{Arc, LazyLock};
use tokio::sync::{mpsc, oneshot};

static POOL: LazyLock<Pool<Held>> = LazyLock::new(|| Pool::new(EngineId::Claude));

pub(super) struct Held {
    pub(super) engine: EngineProcess,
    pub(super) decoder: ClaudeDecoder,
    pub(super) launched: Launched,
    pub(super) heard: Vec<EngineEvent>,
}

fn heard(decoder: &ClaudeDecoder) -> Heard {
    Heard {
        turn_active: decoder.in_turn() || decoder.result_arrived(),
        background: decoder.background_running(),
    }
}

pub(super) fn park(
    thread: ThreadId,
    lodging: Lodging,
    held: Held,
    grace: Arc<dyn InputGrace>,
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
    grace: Arc<dyn InputGrace>,
    residency: Residency,
) {
    let carried = held.decoder.live_keys();
    let mut stay = Stay::Working.after(heard(&held.decoder));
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
                    hand_over(EngineId::Claude, reply, held);
                    return;
                }
                None => break Leaving::Released,
            },
            () = residency.closing().cancelled() => break Leaving::Released,
            line = held.engine.next_line() => {
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => break Leaving::Exited,
                    Err(error) => {
                        let error: &dyn std::error::Error = &error;
                        tracing::warn!(%thread, error, "reading the parked Claude session failed");
                        break Leaving::Broken;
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
                let next = stay.after(heard(&held.decoder));
                match (stay, next) {
                    (Stay::Woken, _) | (Stay::Settling, Stay::Settling) => {}
                    (_, Stay::Woken) => {
                        settle = None;
                        held.engine.note("Claude started a turn of its own; asking Forge for a run");
                        residency.tell(ResidentNews::Woke {
                            engine: EngineId::Claude,
                            thread: thread.clone(),
                            lodging,
                        });
                    }
                    (_, Stay::Settling) => settle = Some(grace.countdown()),
                    (_, Stay::Working) => settle = None,
                }
                stay = next;
            }
            () = counted_down(&mut settle), if settle.is_some() => break Leaving::Settled,
        }
    };
    if !POOL.forget(&thread, lodging) {
        match (leaving, claims.recv().await) {
            (Leaving::Settled, Some(reply)) => {
                held.engine
                    .note("a new run takes over the parked session as it settled");
                hand_over(EngineId::Claude, reply, held);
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
    residency.tell(ResidentNews::Closed {
        thread,
        lodging,
        carried,
        settled,
    });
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
            finish_within_grace(held).await;
        }
        Leaving::Exited => finish_within_grace(held).await,
        Leaving::Broken | Leaving::Released => held.engine.kill().await,
    }
    let heard = std::mem::take(&mut held.heard);
    let finished = held.decoder.finish();
    let settled = settled_statuses(heard.into_iter().chain(finished));
    tracing::info!(%thread, ?leaving, settled = settled.len(), "the parked Claude session closed");
    settled
}

async fn finish_within_grace(held: &mut Held) {
    if tokio::time::timeout(EXIT_GRACE, held.engine.finish())
        .await
        .is_err()
    {
        held.engine.kill().await;
    }
}
