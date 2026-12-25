use super::{CallSecret, Computers, Held, PeerAnswer, PeerCall};
use crate::desk::{DeskFailure, Origin, Reply};
use artisan_api::{DeviceId, ThreadId};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until, timeout},
};
use tokio_util::task::AbortOnDropHandle;

const WAIT: Duration = Duration::from_secs(20);
const REPORTED: usize = 60;
const LEASE: Duration = Duration::from_secs(10);

type Settled = Option<Result<Reply, DeskFailure>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listening {
    Now(u32),
    Until(Instant),
}

#[derive(Debug)]
struct Served {
    settled: watch::Receiver<Settled>,
    listening: Arc<watch::Sender<Listening>>,
    _task: AbortOnDropHandle<()>,
}

#[derive(Debug, Default)]
pub(super) struct ServedCalls(Mutex<HashMap<CallSecret, Served>>);

impl ServedCalls {
    fn held(&self) -> MutexGuard<'_, HashMap<CallSecret, Served>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Listener(Arc<watch::Sender<Listening>>);

impl Listener {
    fn join(listening: Arc<watch::Sender<Listening>>) -> Self {
        listening.send_modify(|state| {
            *state = Listening::Now(match *state {
                Listening::Now(count) => count + 1,
                Listening::Until(_) => 1,
            });
        });
        Self(listening)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.send_modify(|state| {
            *state = match *state {
                Listening::Now(count) if count > 1 => Listening::Now(count - 1),
                Listening::Now(_) | Listening::Until(_) => Listening::Until(Instant::now() + LEASE),
            };
        });
    }
}

async fn abandoned(mut listening: watch::Receiver<Listening>) {
    loop {
        let state = *listening.borrow_and_update();
        let lapsed = async {
            match state {
                Listening::Now(_) => std::future::pending().await,
                Listening::Until(until) => sleep_until(until).await,
            }
        };
        tokio::select! {
            () = lapsed => return,
            changed = listening.changed() => if changed.is_err() {
                return;
            },
        }
    }
}

fn reported(text: &str) -> String {
    let plain: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|letter| !letter.is_control())
        .take(REPORTED)
        .collect();
    if plain.is_empty() {
        "unnamed".to_owned()
    } else {
        plain
    }
}

fn apart(client: &DeviceId, thread: &ThreadId) -> ThreadId {
    ThreadId(format!("{}/{}", client.0, thread.0))
}

impl Computers {
    pub async fn start_for_peer(
        &self,
        client: &DeviceId,
        call: PeerCall,
        removed: impl Future<Output = ()> + Send + 'static,
    ) -> PeerAnswer {
        let held = Held {
            secret: call.secret.clone(),
        };
        match self.calls.held().entry(call.secret.clone()) {
            Entry::Occupied(_) => return PeerAnswer::InUse {},
            Entry::Vacant(free) => {
                free.insert(self.serve(client, call, removed));
            }
        }
        self.wait_for_peer(&held).await
    }

    fn serve(
        &self,
        client: &DeviceId,
        call: PeerCall,
        removed: impl Future<Output = ()> + Send + 'static,
    ) -> Served {
        let (settle, settled) = watch::channel(None);
        let (listening, left) = watch::channel(Listening::Until(Instant::now() + LEASE));
        let computers = self.clone();
        let thread = apart(client, &call.thread);
        let task = tokio::spawn(async move {
            let PeerCall {
                secret,
                computer,
                name,
                command,
                ..
            } = call;
            let name = format!(
                "{} (an agent, says it is on {})",
                reported(&name),
                reported(&computer)
            );
            let serving = async {
                let answer = computers
                    .run_here(Origin::Elsewhere, &thread, &name, &command)
                    .await;
                settle.send_replace(Some(answer));
                std::future::pending::<()>().await;
            };
            tokio::select! {
                () = serving => {}
                () = abandoned(left) => {
                    tracing::debug!(%thread, "let go of a computer call nobody waits for");
                }
                () = removed => {
                    tracing::info!(%thread, "stopped a computer call from a removed client");
                }
            }
            drop(computers.calls.held().remove(&secret));
        });
        Served {
            settled,
            listening: Arc::new(listening),
            _task: AbortOnDropHandle::new(task),
        }
    }

    pub async fn wait_for_peer(&self, call: &Held) -> PeerAnswer {
        let Some((mut settled, listening)) = self
            .calls
            .held()
            .get(&call.secret)
            .map(|served| (served.settled.clone(), Arc::clone(&served.listening)))
        else {
            return PeerAnswer::Unknown {};
        };
        let _listener = Listener::join(listening);
        match timeout(WAIT, settled.wait_for(Option::is_some)).await {
            Ok(Ok(settled)) => match settled.as_ref() {
                Some(Ok(reply)) => PeerAnswer::Answered {
                    reply: reply.clone(),
                },
                Some(Err(failure)) => PeerAnswer::Failed {
                    failure: failure.clone(),
                },
                None => {
                    unreachable!("invariant: a computer call was waited for until it settled")
                }
            },
            Ok(Err(_withdrawn)) => PeerAnswer::Unknown {},
            Err(_elapsed) => PeerAnswer::Working {},
        }
    }

    pub fn withdraw_for_peer(&self, call: &Held) -> PeerAnswer {
        drop(self.calls.held().remove(&call.secret));
        PeerAnswer::Unknown {}
    }
}
