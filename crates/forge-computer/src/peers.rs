mod serve;

use crate::{
    command::Command,
    desk::{DeskFailure, Origin, Reply, Run},
};
use artisan_account::ReachableMachine;
use artisan_api::ThreadId;
use forge_mcp::machines::{Machines, MachinesError};
use forge_runs::{Hub, Refused};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serve::ServedCalls;
use std::{sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

const ANSWER_WITHIN: Duration = Duration::from_mins(10);
const LIST_WITHIN: Duration = Duration::from_secs(5);
const RETRY_AFTER: Duration = Duration::from_secs(1);
const LOOK_EVERY: Duration = Duration::from_secs(30);
const LOST_POLLS: u32 = 3;
const RECEIPT_LIMIT: usize = 1 << 20;

const SECRET_BYTES: usize = 16;

pub const CALLS_PATH: &str = "/computer/calls";
pub const WAIT_PATH: &str = "/computer/calls/wait";
pub const WITHDRAW_PATH: &str = "/computer/calls/withdraw";

pub trait NamesWindows: Send + Sync {
    fn name(&self) -> BoxFuture<'_, String>;
}

#[derive(Clone)]
enum Home {
    Desk(Arc<dyn Run>),
    InWsl(Arc<dyn NamesWindows>),
}

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CallSecret([u8; SECRET_BYTES]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a computer call needs a secret of {SECRET_BYTES} random bytes, written as hex")]
pub struct NotASecret;

impl CallSecret {
    fn fresh() -> Result<Self, getrandom::Error> {
        let mut bytes = [0; SECRET_BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(Self(bytes))
    }
}

impl std::fmt::Debug for CallSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CallSecret(..)")
    }
}

impl TryFrom<String> for CallSecret {
    type Error = NotASecret;

    fn try_from(text: String) -> Result<Self, NotASecret> {
        let mut bytes = [0; SECRET_BYTES];
        match hex::decode_to_slice(text, &mut bytes) {
            Ok(()) => Ok(Self(bytes)),
            Err(_) => Err(NotASecret),
        }
    }
}

impl From<CallSecret> for String {
    fn from(secret: CallSecret) -> Self {
        hex::encode(secret.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Held {
    pub(crate) secret: CallSecret,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PeerCall {
    pub(crate) secret: CallSecret,
    pub(crate) computer: String,
    pub(crate) thread: ThreadId,
    pub(crate) name: String,
    pub(crate) command: Command,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PeerAnswer {
    Working {},
    Answered { reply: Reply },
    Failed { failure: DeskFailure },
    InUse {},
    Unknown {},
}

#[derive(Debug, thiserror::Error)]
pub enum ComputerCallError {
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error(transparent)]
    Desk(#[from] DeskFailure),
    #[error("{machine}: {failure}")]
    There {
        machine: String,
        failure: DeskFailure,
    },
    #[error(
        "{machine} can't be reached right now, or its Artisan is too old to share its apps with agents"
    )]
    Reach {
        machine: String,
        #[source]
        source: Box<MachinesError>,
    },
    #[error(
        "The Forge on {machine} restarted before the action finished. Look before you repeat it."
    )]
    Lost { machine: String },
    #[error("{machine} didn't answer within {} minutes.", within.as_secs() / 60)]
    TimedOut {
        machine: String,
        within: Duration,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("draw a secret for a call to {machine}")]
    Secret {
        machine: String,
        #[source]
        source: getrandom::Error,
    },
    #[error("list the user's computers")]
    List(#[source] Box<MachinesError>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Here,
    There(ReachableMachine),
}

impl Place {
    pub(crate) fn key(&self) -> &str {
        match self {
            Self::Here => "",
            Self::There(machine) => &machine.id,
        }
    }

    pub(crate) fn words(&self) -> &str {
        match self {
            Self::Here => "this computer",
            Self::There(machine) => &machine.label,
        }
    }
}

#[derive(Clone)]
pub struct Computers {
    home: Home,
    machines: Machines,
    calls: Arc<ServedCalls>,
}

impl std::fmt::Debug for Computers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Computers").finish_non_exhaustive()
    }
}

fn labelled<'a>(machines: &'a [ReachableMachine], wanted: &str) -> Option<&'a ReachableMachine> {
    machines
        .iter()
        .find(|machine| machine.id == wanted || machine.label.eq_ignore_ascii_case(wanted))
}

fn names(machines: &[ReachableMachine]) -> String {
    machines
        .iter()
        .map(|machine| machine.label.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

impl Computers {
    pub fn desk<B, S>(desk: crate::desk::Desk<B, S>, machines: Machines) -> Self
    where
        B: forge_desktop::shared::Backend,
        S: crate::attach::Source,
    {
        Self::at(Home::Desk(Arc::new(desk)), machines)
    }

    #[must_use]
    pub fn in_wsl(windows: Arc<dyn NamesWindows>, machines: Machines) -> Self {
        Self::at(Home::InWsl(windows), machines)
    }

    fn at(home: Home, machines: Machines) -> Self {
        Self {
            home,
            machines,
            calls: Arc::default(),
        }
    }

    async fn anyone_else(&self) -> bool {
        match self.others().await {
            Ok(machines) => !machines.is_empty(),
            Err(error) => {
                tracing::debug!(error = %diagnostics::chain(&error), "look for the user's other computers");
                false
            }
        }
    }

    async fn look_again(&self) {
        match self.machines {
            Machines::Unenrolled => std::future::pending().await,
            Machines::Enrolled(_) => sleep(LOOK_EVERY).await,
        }
    }

    async fn offer_until_it_may_change(&self, hub: &Hub) {
        match &self.home {
            Home::Desk(desk) if desk.installed() => {
                hub.offer_computer(true);
                desk.installed_differs(true).await;
            }
            Home::Desk(desk) => {
                hub.offer_computer(self.anyone_else().await);
                tokio::select! {
                    () = desk.installed_differs(false) => {}
                    () = self.look_again() => {}
                }
            }
            Home::InWsl(_) => {
                hub.offer_computer(self.anyone_else().await);
                self.look_again().await;
            }
        }
    }

    pub async fn keep_offering(self, hub: Hub, stop: CancellationToken) {
        loop {
            tokio::select! {
                () = self.offer_until_it_may_change(&hub) => {}
                () = stop.cancelled() => return,
            }
        }
    }

    async fn others(&self) -> Result<Vec<ReachableMachine>, ComputerCallError> {
        self.machines
            .others()
            .await
            .map_err(|error| ComputerCallError::List(Box::new(error)))
    }

    pub(crate) async fn elsewhere(&self) -> Option<String> {
        match timeout(LIST_WITHIN, self.others()).await {
            Ok(Ok(machines)) if machines.is_empty() => None,
            Ok(Ok(machines)) => Some(format!("Other computers: {}.", names(&machines))),
            Ok(Err(error)) => {
                tracing::debug!(error = %diagnostics::chain(&error), "name the user's other computers");
                None
            }
            Err(error) => {
                tracing::debug!(%error, "name the user's other computers");
                None
            }
        }
    }

    pub(crate) async fn place(&self, host: Option<&str>) -> Result<Place, ComputerCallError> {
        match (host, &self.home) {
            (None, Home::Desk(_)) => Ok(Place::Here),
            (None, Home::InWsl(windows)) => {
                let name = windows.name().await;
                let machines = self.others().await?;
                labelled(&machines, &name).map_or_else(
                    || {
                        Err(Refused(format!(
                            "This Forge runs inside WSL, which has no desktop of its own. To use apps on {name}, Artisan must be installed on Windows itself, running and signed in to the same account.{}",
                            if machines.is_empty() {
                                String::new()
                            } else {
                                format!(" Computers you can pass as host: {}.", names(&machines))
                            }
                        ))
                        .into())
                    },
                    |machine| Ok(Place::There(machine.clone())),
                )
            }
            (Some(wanted), home) => {
                if let Some(target) = self
                    .machines
                    .resolve(wanted)
                    .await
                    .map_err(|error| ComputerCallError::List(Box::new(error)))?
                {
                    return match (target, home) {
                        (forge_mcp::machines::Target::There(machine), _) => {
                            Ok(Place::There(machine))
                        }
                        (forge_mcp::machines::Target::Here, Home::Desk(_)) => Ok(Place::Here),
                        (forge_mcp::machines::Target::Here, Home::InWsl(_)) => {
                            Box::pin(self.place(None)).await
                        }
                    };
                }
                let machines = self.others().await?;
                Err(Refused(if machines.is_empty() {
                    format!("No computer is called {wanted:?}. This is the only one on the user's account.")
                } else {
                    format!(
                        "No computer is called {wanted:?}. Computers: {}.",
                        names(&machines)
                    )
                })
                .into())
            }
        }
    }

    async fn run_here(
        &self,
        origin: Origin,
        thread: &ThreadId,
        name: &str,
        command: &Command,
    ) -> Result<Reply, DeskFailure> {
        match &self.home {
            Home::Desk(desk) => desk.run(origin, thread, name, command).await,
            Home::InWsl(windows) => Err(DeskFailure::Refused {
                text: format!(
                    "This Forge runs inside WSL, which has no desktop of its own. Use {} instead.",
                    windows.name().await
                ),
            }),
        }
    }

    pub(crate) async fn run(
        &self,
        place: &Place,
        thread: &ThreadId,
        name: &str,
        command: Command,
    ) -> Result<Reply, ComputerCallError> {
        match place {
            Place::Here => Ok(self.run_here(Origin::Here, thread, name, &command).await?),
            Place::There(machine) => self.call(machine, thread, name, command).await,
        }
    }

    async fn call(
        &self,
        machine: &ReachableMachine,
        thread: &ThreadId,
        name: &str,
        command: Command,
    ) -> Result<Reply, ComputerCallError> {
        let secret = CallSecret::fresh().map_err(|source| ComputerCallError::Secret {
            machine: machine.label.clone(),
            source,
        })?;
        let call = PeerCall {
            secret,
            computer: gethostname::gethostname().to_string_lossy().into_owned(),
            thread: thread.clone(),
            name: name.to_owned(),
            command,
        };
        let withdraw = Withdraw {
            armed: true,
            machines: self.machines.clone(),
            machine: machine.clone(),
            secret: call.secret.clone(),
        };
        let answer = timeout(ANSWER_WITHIN, self.exchange(machine, &call))
            .await
            .map_err(|source| ComputerCallError::TimedOut {
                machine: machine.label.clone(),
                within: ANSWER_WITHIN,
                source,
            })?;
        if !matches!(answer, Err(ComputerCallError::Reach { .. })) {
            withdraw.disarm();
        }
        answer
    }

    async fn exchange(
        &self,
        machine: &ReachableMachine,
        call: &PeerCall,
    ) -> Result<Reply, ComputerCallError> {
        let label = || machine.label.clone();
        let body =
            serde_json::to_value(call).expect("invariant: a computer call always encodes as JSON");
        let held = serde_json::to_value(Held {
            secret: call.secret.clone(),
        })
        .expect("invariant: a held computer call always encodes as JSON");
        let mut answer = self.send(machine, CALLS_PATH, body).await;
        let mut lost = 0;
        loop {
            match answer {
                Ok(PeerAnswer::Answered { reply }) => return Ok(reply),
                Ok(PeerAnswer::Failed { failure }) => {
                    return Err(ComputerCallError::There {
                        machine: label(),
                        failure,
                    });
                }
                Ok(PeerAnswer::Unknown {} | PeerAnswer::InUse {}) => {
                    return Err(ComputerCallError::Lost { machine: label() });
                }
                Ok(PeerAnswer::Working {}) => lost = 0,
                Err(source) => {
                    lost += 1;
                    if lost > LOST_POLLS {
                        return Err(ComputerCallError::Reach {
                            machine: label(),
                            source: Box::new(source),
                        });
                    }
                    tracing::debug!(machine = %machine.id, "ask again about a computer call: {}", diagnostics::chain(&source));
                    sleep(RETRY_AFTER).await;
                }
            }
            answer = self.send(machine, WAIT_PATH, held.clone()).await;
        }
    }

    async fn send(
        &self,
        machine: &ReachableMachine,
        path: &str,
        body: Value,
    ) -> Result<PeerAnswer, MachinesError> {
        self.machines
            .call_alone(
                machine,
                "POST",
                path,
                Some(body),
                artisan_api::TUNNEL_BODY_MAX_BYTES,
            )
            .await
    }
}

struct Withdraw {
    armed: bool,
    machines: Machines,
    machine: ReachableMachine,
    secret: CallSecret,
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
        let (machines, machine, held) = (
            self.machines.clone(),
            self.machine.clone(),
            Held {
                secret: self.secret.clone(),
            },
        );
        tokio::spawn(async move {
            let held = serde_json::to_value(held)
                .expect("invariant: a held computer call always encodes as JSON");
            let withdrawn: Result<PeerAnswer, _> = machines
                .call_alone(&machine, "POST", WITHDRAW_PATH, Some(held), RECEIPT_LIMIT)
                .await;
            if let Err(error) = withdrawn {
                tracing::warn!(machine = %machine.id, "withdraw a computer call: {}", diagnostics::chain(&error));
            }
        });
    }
}

#[cfg(test)]
#[path = "../tests/peers.rs"]
mod tests;
