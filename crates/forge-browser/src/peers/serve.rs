use super::{PeerAnswer, PeerBrowser, PeerCall, PeerCallId, PeerFailure};
use crate::broker::Broker;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;

const WAIT: Duration = Duration::from_secs(20);
const LEASE: Duration = Duration::from_secs(60);

type Settled = Option<Result<Value, PeerFailure>>;

#[derive(Debug)]
struct Served {
    settled: watch::Receiver<Settled>,
    asked: Arc<watch::Sender<Instant>>,
    _task: AbortOnDropHandle<()>,
}

#[derive(Debug, Default)]
pub(crate) struct ServedCalls(Mutex<HashMap<PeerCallId, Served>>);

impl ServedCalls {
    fn held(&self) -> MutexGuard<'_, HashMap<PeerCallId, Served>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn abandoned(mut asked: watch::Receiver<Instant>) {
    loop {
        let until = *asked.borrow_and_update() + LEASE;
        tokio::select! {
            () = tokio::time::sleep_until(until) => return,
            changed = asked.changed() => if changed.is_err() {
                return;
            },
        }
    }
}

impl Broker {
    #[must_use]
    pub fn for_peers(&self) -> Vec<PeerBrowser> {
        self.browsers()
            .paired()
            .iter()
            .map(|browser| PeerBrowser {
                id: browser.id.clone(),
                name: browser.name.clone(),
                connection: browser.connection.clone(),
            })
            .collect()
    }

    pub async fn start_for_peer(&self, call: PeerCall) -> PeerAnswer {
        let id = call.id.clone();
        self.peer_calls()
            .held()
            .entry(id.clone())
            .or_insert_with(|| self.serve_peer(call));
        self.wait_for_peer(&id).await
    }

    fn serve_peer(&self, call: PeerCall) -> Served {
        let (settle, settled) = watch::channel(None);
        let (asked, asking) = watch::channel(Instant::now());
        let broker = self.clone();
        let task = tokio::spawn(async move {
            let PeerCall {
                id,
                thread,
                title,
                browser,
                command,
            } = call;
            let working = broker.call(&thread, &title, Some(&browser), &command);
            tokio::select! {
                answer = working => {
                    settle.send_replace(Some(answer.map_err(PeerFailure::from)));
                    abandoned(asking).await;
                }
                () = abandoned(asking.clone()) => {
                    tracing::info!(%thread, %browser, call = %id, "withdrew a browser call no machine waits for");
                }
            }
            broker.peer_calls().held().remove(&id);
        });
        Served {
            settled,
            asked: Arc::new(asked),
            _task: AbortOnDropHandle::new(task),
        }
    }

    pub async fn wait_for_peer(&self, id: &PeerCallId) -> PeerAnswer {
        let Some((mut settled, asked)) = self
            .peer_calls()
            .held()
            .get(id)
            .map(|served| (served.settled.clone(), Arc::clone(&served.asked)))
        else {
            return PeerAnswer::Unknown {};
        };
        asked.send_replace(Instant::now());
        let answer = match tokio::time::timeout(WAIT, settled.wait_for(Option::is_some)).await {
            Ok(Ok(settled)) => match settled.as_ref() {
                Some(Ok(value)) => PeerAnswer::Answered {
                    value: value.clone(),
                },
                Some(Err(failure)) => PeerAnswer::Failed {
                    failure: failure.clone(),
                },
                None => {
                    unreachable!("invariant: browser call {id} was waited for until it settled")
                }
            },
            Ok(Err(_withdrawn)) => PeerAnswer::Unknown {},
            Err(_elapsed) => PeerAnswer::Working {},
        };
        asked.send_replace(Instant::now());
        answer
    }

    pub fn withdraw_for_peer(&self, id: &PeerCallId) -> PeerAnswer {
        drop(self.peer_calls().held().remove(id));
        PeerAnswer::Unknown {}
    }
}
