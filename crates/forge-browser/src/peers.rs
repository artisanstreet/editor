mod route;
mod serve;

pub(crate) use route::{Place, Standing};
pub(crate) use serve::ServedCalls;

use crate::broker::{Broker, CallError};
use crate::command::Command;
use crate::wire::Failure;
use artisan_account::ReachableMachine;
use artisan_api::{BrowserConnection, BrowserId, ThreadId};
use forge_mcp::machines::{Machines, MachinesError};
use futures::StreamExt as _;
use route::{Peer, Routes};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const BACKGROUND_REQUESTS: usize = 3;
const LOOK_EVERY: Duration = Duration::from_secs(30);
const LIST_WITHIN: Duration = Duration::from_secs(15);
const RELAY_MARGIN: Duration = Duration::from_secs(45);
const RETRY_AFTER: Duration = Duration::from_secs(1);
const LOST_POLLS: u32 = 3;
const LIST_LIMIT: usize = 1 << 20;

enum Discovery {
    Background,
    Requested,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerBrowser {
    pub id: BrowserId,
    pub name: String,
    pub connection: BrowserConnection,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PeerCallId(String);

impl PeerCallId {
    fn fresh() -> Self {
        Self(ThreadId::new().0)
    }
}

impl From<String> for PeerCallId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

impl std::fmt::Display for PeerCallId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PeerCall {
    pub(crate) id: PeerCallId,
    pub(crate) thread: ThreadId,
    pub(crate) title: String,
    pub(crate) browser: BrowserId,
    pub(crate) command: Command,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PeerAnswer {
    Working {},
    Answered { value: Value },
    Failed { failure: PeerFailure },
    Unknown {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum PeerFailure {
    #[error("That browser isn't paired there anymore.")]
    Gone {},
    #[error("{name} isn't connected. Ask the user to open it; the extension connects by itself.")]
    Away { name: String },
    #[error("Forge is updating there. Use the browser again in a moment.")]
    Updating {},
    #[error("The browser disconnected before it answered.")]
    Disconnected {},
    #[error("The browser didn't answer within {seconds} s.")]
    TimedOut { seconds: u64 },
    #[error("{failure}")]
    Refused { failure: Failure },
    #[error("Forge couldn't read its paired browsers there.")]
    Internal {},
}

impl From<CallError> for PeerFailure {
    fn from(error: CallError) -> Self {
        match error {
            CallError::NonePaired | CallError::Offline | CallError::Gone { .. } => Self::Gone {},
            CallError::Away { name, .. } => Self::Away { name },
            CallError::Updating => Self::Updating {},
            CallError::Disconnected { .. } => Self::Disconnected {},
            CallError::TimedOut { within, .. } => Self::TimedOut {
                seconds: within.as_secs(),
            },
            CallError::Failed { failure, .. } => Self::Refused { failure },
            CallError::Load(_) => Self::Internal {},
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PeerCallError {
    #[error("the browser request was not sent to {machine}")]
    Dial {
        machine: String,
        #[source]
        source: Box<artisan_account::relay_client::DialRelayError>,
    },
    #[error("reach the Forge on {machine}")]
    Reach {
        machine: String,
        #[source]
        source: Box<MachinesError>,
    },
    #[error("The browser on {machine} answered: {failure}")]
    Failed {
        machine: String,
        failure: PeerFailure,
    },
    #[error(
        "The Forge on {machine} has no record of this browser call. Check the browser before retrying."
    )]
    Lost { machine: String },
    #[error("The browser on {machine} didn't answer within {} s.", within.as_secs())]
    TimedOut {
        machine: String,
        within: Duration,
        #[source]
        source: tokio::time::error::Elapsed,
    },
}

#[derive(Clone, Debug)]
pub struct Peers(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    machines: Machines,
    broker: Broker,
    routes: Mutex<Routes>,
}

impl Peers {
    #[must_use]
    pub fn new(machines: Machines, broker: Broker) -> Self {
        Self(Arc::new(Inner {
            machines,
            broker,
            routes: Mutex::new(Routes::default()),
        }))
    }

    pub(crate) fn broker(&self) -> &Broker {
        &self.0.broker
    }

    fn routes(&self) -> MutexGuard<'_, Routes> {
        self.0.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn keep_looking(self, stop: CancellationToken) {
        if matches!(self.0.machines, Machines::Unenrolled) {
            return;
        }
        loop {
            tokio::select! {
                () = self.discover(Discovery::Background) => {}
                () = stop.cancelled() => return,
            }
            tokio::select! {
                () = tokio::time::sleep(LOOK_EVERY) => {}
                () = stop.cancelled() => return,
            }
        }
    }

    pub async fn look(&self) {
        self.discover(Discovery::Requested).await;
    }

    async fn discover(&self, discovery: Discovery) {
        let machines = match self.0.machines.others().await {
            Ok(machines) => machines,
            Err(error) => {
                tracing::debug!(
                    "look for browsers on other machines: {}",
                    diagnostics::chain(&error)
                );
                return;
            }
        };
        let limit = match discovery {
            Discovery::Background => BACKGROUND_REQUESTS,
            Discovery::Requested => machines.len().max(1),
        };
        let found = futures::stream::iter(
            machines
                .into_iter()
                .map(|machine| async move { self.ask(&machine).await }),
        )
        .buffered(limit)
        .flat_map(futures::stream::iter)
        .collect::<Vec<_>>()
        .await;
        self.0.broker.offer_elsewhere(!found.is_empty());
        self.routes().learn(found);
    }

    async fn ask(&self, machine: &ReachableMachine) -> Vec<Peer> {
        let listed = tokio::time::timeout(
            LIST_WITHIN,
            self.0.machines.call_alone::<Vec<PeerBrowser>>(
                machine,
                "GET",
                "/browsers",
                None,
                LIST_LIMIT,
            ),
        )
        .await;
        match listed {
            Ok(Ok(browsers)) => browsers
                .into_iter()
                .map(|browser| Peer {
                    machine: machine.clone(),
                    browser,
                })
                .collect(),
            Ok(Err(error)) => {
                tracing::debug!(machine = %machine.id, "list the browsers of another machine: {}", diagnostics::chain(&error));
                Vec::new()
            }
            Err(error) => {
                tracing::debug!(machine = %machine.id, "list the browsers of another machine: {error}");
                Vec::new()
            }
        }
    }

    pub(crate) async fn place(
        &self,
        thread: &ThreadId,
        wanted: Option<&str>,
    ) -> Result<Place, forge_runs::Refused> {
        let now = self.0.broker.now();
        let choose = || {
            let here = self.0.broker.standing(thread);
            self.routes().choose(thread, wanted, &here, now)
        };
        if let Ok(place) = choose() {
            return Ok(place);
        }
        self.look().await;
        choose()
    }

    pub(crate) fn everywhere(&self, thread: &ThreadId) -> Vec<route::Listed> {
        let here = self.0.broker.standing(thread);
        self.routes().listed(thread, &here)
    }

    pub(crate) async fn call(
        &self,
        thread: &ThreadId,
        title: &str,
        peer: &Peer,
        command: &Command,
    ) -> Result<Value, PeerCallError> {
        let within = command.answer_within().saturating_add(RELAY_MARGIN);
        let id = PeerCallId::fresh();
        let call = PeerCall {
            id: id.clone(),
            thread: thread.clone(),
            title: title.to_owned(),
            browser: peer.browser.id.clone(),
            command: command.clone(),
        };
        let withdraw = Withdraw {
            armed: true,
            machines: self.0.machines.clone(),
            machine: peer.machine.clone(),
            id,
        };
        let answer = tokio::time::timeout(within, self.exchange(peer, &call))
            .await
            .map_err(|source| PeerCallError::TimedOut {
                machine: peer.machine.label.clone(),
                within,
                source,
            })?;
        if !matches!(answer, Err(PeerCallError::Reach { .. })) {
            withdraw.disarm();
        }
        if matches!(
            &answer,
            Err(PeerCallError::Failed {
                failure: PeerFailure::Gone {},
                ..
            })
        ) {
            self.routes().forget(&peer.browser.id);
        }
        answer
    }

    async fn exchange(&self, peer: &Peer, call: &PeerCall) -> Result<Value, PeerCallError> {
        let machine = &peer.machine;
        let label = || machine.label.clone();
        let body =
            serde_json::to_value(call).expect("invariant: a browser call always encodes as JSON");
        let mut answer = self
            .send(machine, "POST", "/browsers/calls", Some(body))
            .await;
        if let Err(MachinesError::Dial(source)) = answer {
            return Err(PeerCallError::Dial {
                machine: label(),
                source: Box::new(source),
            });
        }
        let path = format!("/browsers/calls/{}", call.id);
        let mut lost = 0;
        loop {
            match answer {
                Ok(PeerAnswer::Answered { value }) => return Ok(value),
                Ok(PeerAnswer::Failed { failure }) => {
                    return Err(PeerCallError::Failed {
                        machine: label(),
                        failure,
                    });
                }
                Ok(PeerAnswer::Unknown {}) => return Err(PeerCallError::Lost { machine: label() }),
                Ok(PeerAnswer::Working {}) => lost = 0,
                Err(source) => {
                    lost += 1;
                    if lost > LOST_POLLS {
                        return Err(PeerCallError::Reach {
                            machine: label(),
                            source: Box::new(source),
                        });
                    }
                    tracing::debug!(machine = %machine.id, call = %call.id, "ask again about a browser call: {}", diagnostics::chain(&source));
                    tokio::time::sleep(RETRY_AFTER).await;
                }
            }
            answer = self.send(machine, "GET", &path, None).await;
        }
    }

    async fn send(
        &self,
        machine: &ReachableMachine,
        method: &'static str,
        path: &str,
        body: Option<Value>,
    ) -> Result<PeerAnswer, MachinesError> {
        self.0
            .machines
            .call_alone(
                machine,
                method,
                path,
                body,
                artisan_api::TUNNEL_BODY_MAX_BYTES,
            )
            .await
    }
}

struct Withdraw {
    armed: bool,
    machines: Machines,
    machine: ReachableMachine,
    id: PeerCallId,
}

impl Withdraw {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for Withdraw {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let (machines, machine, id) =
            (self.machines.clone(), self.machine.clone(), self.id.clone());
        tokio::spawn(async move {
            let path = format!("/browsers/calls/{id}");
            let withdrawn: Result<PeerAnswer, _> = machines
                .call_alone(&machine, "DELETE", &path, None, LIST_LIMIT)
                .await;
            if let Err(error) = withdrawn {
                tracing::debug!(machine = %machine.id, call = %id, "withdraw a browser call: {}", diagnostics::chain(&error));
            }
        });
    }
}
