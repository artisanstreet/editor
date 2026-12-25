use super::{ClaudeDecoder, EXIT_GRACE, InputGrace, counted_down};
use crate::process::EngineProcess;
pub(super) use crate::resident::{
    Claim, Departure, Handover, Heard, Leaving, Opening, Pool, RECOVERY_PROMPT, Stay, Tenancy,
    hand_over, outlasts, settled_statuses,
};
use crate::{EngineEvent, Lodging, Residency, ResidentNews};
use artisan_api::{EngineId, ThreadId};
use futures::future::BoxFuture;
use std::sync::{Arc, LazyLock};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

static POOL: LazyLock<Pool<Held>> = LazyLock::new(|| Pool::new(EngineId::Claude));

pub(super) struct Held {
    pub(super) engine: EngineProcess,
    pub(super) decoder: ClaudeDecoder,
    pub(super) tenancy: Tenancy,
    pub(super) heard: Vec<EngineEvent>,
}

pub(super) fn heard(decoder: &ClaudeDecoder) -> Heard {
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
                    hand_over(EngineId::Claude, reply, Handover::Held(Box::new(held)));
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
    let departure = Departure {
        leaving,
        owed: leaving.owes(stay),
    };
    let closing = residency.closing();
    let departed = depart(
        &thread,
        lodging,
        held,
        departure,
        &mut claims,
        grace.length(),
        closing,
    )
    .await;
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
    grace: std::time::Duration,
    closing: &CancellationToken,
) -> Option<Held> {
    if matches!(leaving, Leaving::Exited | Leaving::Broken) {
        close(thread, &mut held, leaving, grace).await;
    }
    let claim = POOL
        .last_claim(thread, lodging, owed, closing, claims)
        .await;
    match (leaving, claim) {
        (Leaving::Settled, Some(reply)) => {
            held.engine
                .note("a new run takes over the parked session as it settled");
            hand_over(EngineId::Claude, reply, Handover::Held(Box::new(held)));
            None
        }
        (Leaving::Exited | Leaving::Broken, Some(reply)) => {
            hand_over(EngineId::Claude, reply, Handover::Lost(Box::new(held)));
            None
        }
        (Leaving::Released, Some(reply)) => {
            hand_over(EngineId::Claude, reply, Handover::Gone);
            close(thread, &mut held, leaving, grace).await;
            Some(held)
        }
        (Leaving::Settled | Leaving::Released, None) => {
            close(thread, &mut held, leaving, grace).await;
            Some(held)
        }
        (Leaving::Exited | Leaving::Broken, None) => Some(held),
    }
}

async fn close(thread: &ThreadId, held: &mut Held, leaving: Leaving, grace: std::time::Duration) {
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
    let finished = held.decoder.finish();
    held.heard.extend(finished);
    tracing::info!(%thread, ?leaving, "the parked Claude session closed");
}

async fn finish_within_grace(held: &mut Held) {
    if tokio::time::timeout(EXIT_GRACE, held.engine.finish())
        .await
        .is_err()
    {
        held.engine.kill().await;
    }
}
