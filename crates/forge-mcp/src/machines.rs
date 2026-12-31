use artisan_account::relay_client::{
    DialRelayError, Fleet, RelayCallError, RelayClient, TicketIssuer,
};
use artisan_account::{CoreMachineClient, ReachableMachine, network::NetworkError};
use artisan_api::{
    AgentQuestion, AgentState, Answer, InspectorSummary, Item, ItemId, ItemKind, PeerAgent,
    PeerWatch, QuestionAnswer, ThreadId,
};
use forge_runs::{Hub, RemoteMove, WatchedAgent};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Machines {
    Unenrolled,
    Enrolled(Arc<Enrolled>),
}

#[derive(Debug)]
pub struct Enrolled {
    core: CoreMachineClient,
    relay_base: String,
    fleet: Fleet,
    routes: tokio::sync::Mutex<HashMap<String, RelayClient>>,
    lanes: std::sync::Mutex<HashMap<String, Vec<RelayClient>>>,
    watching: std::sync::Mutex<HashSet<ItemId>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Here,
    There(ReachableMachine),
}

#[derive(Debug, thiserror::Error)]
pub enum MachinesError {
    #[error("list the machines on this Forge's account")]
    List(#[source] NetworkError),
    #[error(transparent)]
    Dial(#[from] DialRelayError),
    #[error("call {method} {path} on machine {machine}")]
    Call {
        machine: String,
        method: &'static str,
        path: String,
        #[source]
        source: RelayCallError,
    },
    #[error("read machine {machine}'s answer to {method} {path}")]
    Decode {
        machine: String,
        method: &'static str,
        path: String,
        #[source]
        source: serde_json::Error,
    },
}

const ANSWER_LIMIT: usize = 8 * 1024 * 1024;
const LANES_KEPT: usize = 4;
const WATCH_SECONDS: u64 = 20;
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LONGEST_RETRY: Duration = Duration::from_mins(1);

impl Machines {
    #[must_use]
    pub fn enrolled(core: CoreMachineClient, relay_base: String) -> Self {
        Self::Enrolled(Arc::new(Enrolled {
            core,
            relay_base,
            fleet: Fleet::default(),
            routes: tokio::sync::Mutex::new(HashMap::new()),
            lanes: std::sync::Mutex::new(HashMap::new()),
            watching: std::sync::Mutex::new(HashSet::new()),
        }))
    }

    pub async fn list(&self) -> Result<Vec<(ReachableMachine, bool)>, MachinesError> {
        match self {
            Self::Unenrolled => Ok(Vec::new()),
            Self::Enrolled(enrolled) => {
                let here = enrolled.core.machine_id().to_owned();
                let machines = enrolled
                    .core
                    .reachable_machines()
                    .await
                    .map_err(MachinesError::List)?;
                Ok(machines
                    .into_iter()
                    .map(|machine| {
                        let is_here = machine.id == here;
                        (machine, is_here)
                    })
                    .collect())
            }
        }
    }

    pub async fn others(&self) -> Result<Vec<ReachableMachine>, MachinesError> {
        Ok(self
            .list()
            .await?
            .into_iter()
            .filter(|(_, is_here)| !is_here)
            .map(|(machine, _)| machine)
            .collect())
    }

    pub(crate) async fn reach(&self, id: &str) -> Result<Option<ReachableMachine>, MachinesError> {
        Ok(self
            .list()
            .await?
            .into_iter()
            .find(|(machine, is_here)| machine.id == id && !is_here)
            .map(|(machine, _)| machine))
    }

    pub(crate) async fn watch_agent(
        &self,
        machine: &ReachableMachine,
        thread: &ThreadId,
        after: Option<AgentState>,
        wait_seconds: u64,
    ) -> Result<PeerAgent, MachinesError> {
        self.call(
            machine,
            "POST",
            &format!("/threads/{thread}/agent-watch"),
            Some(
                serde_json::to_value(PeerWatch {
                    after,
                    wait_seconds,
                })
                .expect("invariant: a watch request always encodes as JSON"),
            ),
        )
        .await
    }

    pub(crate) async fn observe(
        &self,
        machine: &ReachableMachine,
        thread: &ThreadId,
        after: Option<AgentState>,
        wait_seconds: u64,
    ) -> Result<(PeerAgent, Vec<AgentQuestion>), MachinesError> {
        let peer = self
            .watch_agent(machine, thread, after, wait_seconds)
            .await?;
        let questions = if peer.state == AgentState::WaitingForUser {
            self.questions(machine, thread).await?
        } else {
            Vec::new()
        };
        Ok((peer, questions))
    }

    pub(crate) async fn questions(
        &self,
        machine: &ReachableMachine,
        thread: &ThreadId,
    ) -> Result<Vec<AgentQuestion>, MachinesError> {
        let summary: InspectorSummary = self
            .call(
                machine,
                "GET",
                &format!("/threads/{thread}/inspector"),
                None,
            )
            .await?;
        let mut questions = Vec::with_capacity(summary.questions.len());
        for asked in summary.questions {
            let item: Item = self
                .call(machine, "GET", &format!("/items/{}", asked.id), None)
                .await?;
            if let ItemKind::Question {
                blocking,
                questions: parts,
                ..
            } = item.kind
                && let Some(parts) = parts.inline()
            {
                questions.push(AgentQuestion {
                    id: item.id,
                    blocking,
                    questions: parts.to_vec(),
                });
            }
        }
        Ok(questions)
    }

    pub(crate) async fn answer(
        &self,
        machine: &ReachableMachine,
        question: &ItemId,
        answers: Vec<Option<QuestionAnswer>>,
    ) -> Result<(), MachinesError> {
        let body = serde_json::to_value(Answer::Question { answers })
            .expect("invariant: an answer always encodes as JSON");
        let path = format!("/items/{question}/answer");
        let route = self.account_of(machine).route(machine).await?;
        fetch(&route, machine, "POST", &path, Some(body), ANSWER_LIMIT).await?;
        Ok(())
    }

    fn account_of(&self, machine: &ReachableMachine) -> &Enrolled {
        match self {
            Self::Enrolled(enrolled) => enrolled,
            Self::Unenrolled => unreachable!(
                "a remote machine {} resolved on an unenrolled Forge",
                machine.id
            ),
        }
    }

    pub(crate) fn follow(&self, hub: &Hub, agent: WatchedAgent) {
        let Self::Enrolled(enrolled) = self else {
            unreachable!(
                "agent {} runs on machine {} though this Forge has no account",
                agent.agent, agent.machine.id
            );
        };
        if !enrolled.watching().insert(agent.agent.clone()) {
            return;
        }
        let (hub, machines) = (hub.clone(), self.clone());
        tokio::spawn(async move {
            let id = agent.agent.clone();
            tokio::select! {
                () = follow(&hub, &machines, agent) => {}
                () = hub.stopped() => {}
            }
            if let Self::Enrolled(enrolled) = &machines {
                enrolled.watching().remove(&id);
            }
        });
    }

    pub async fn follow_all(&self, hub: &Hub) {
        if matches!(self, Self::Unenrolled) {
            return;
        }
        match hub.watched_remote_agents().await {
            Ok(agents) => {
                for agent in agents {
                    self.follow(hub, agent);
                }
            }
            Err(error) => {
                tracing::error!(
                    "reading the agents on other machines to follow: {}",
                    diagnostics::chain(&error)
                );
            }
        }
    }

    pub async fn resolve(&self, name: &str) -> Result<Option<Target>, MachinesError> {
        let wanted = name.trim();
        Ok(self
            .list()
            .await?
            .into_iter()
            .find(|(machine, _)| machine.id == wanted || machine.label.eq_ignore_ascii_case(wanted))
            .map(|(machine, is_here)| {
                if is_here {
                    Target::Here
                } else {
                    Target::There(machine)
                }
            }))
    }

    pub async fn call<T: serde::de::DeserializeOwned>(
        &self,
        machine: &ReachableMachine,
        method: &'static str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, MachinesError> {
        let route = self.account_of(machine).route(machine).await?;
        exchange(&route, machine, method, path, body, ANSWER_LIMIT).await
    }

    pub async fn tell(
        &self,
        machine: &ReachableMachine,
        method: &'static str,
        path: &str,
    ) -> Result<(), MachinesError> {
        let Self::Enrolled(enrolled) = self else {
            unreachable!(
                "a remote machine {} resolved on an unenrolled Forge",
                machine.id
            );
        };
        enrolled
            .route(machine)
            .await?
            .raw_bytes(method, path, None, ANSWER_LIMIT)
            .await
            .map(drop)
            .map_err(|source| MachinesError::Call {
                machine: machine.id.clone(),
                method,
                path: path.to_owned(),
                source,
            })
    }

    pub async fn call_alone<T: serde::de::DeserializeOwned>(
        &self,
        machine: &ReachableMachine,
        method: &'static str,
        path: &str,
        body: Option<serde_json::Value>,
        limit: usize,
    ) -> Result<T, MachinesError> {
        let enrolled = self.account_of(machine);
        let lane = match enrolled.idle_lane(&machine.id) {
            Some(lane) => lane,
            None => enrolled.dial(machine).await?,
        };
        let answer = exchange(&lane, machine, method, path, body, limit).await;
        if matches!(answer, Ok(_) | Err(MachinesError::Decode { .. })) {
            enrolled.keep_lane(&machine.id, lane);
        }
        answer
    }
}

async fn exchange<T: serde::de::DeserializeOwned>(
    route: &RelayClient,
    machine: &ReachableMachine,
    method: &'static str,
    path: &str,
    body: Option<serde_json::Value>,
    limit: usize,
) -> Result<T, MachinesError> {
    let bytes = fetch(route, machine, method, path, body, limit).await?;
    serde_json::from_slice(&bytes).map_err(|source| MachinesError::Decode {
        machine: machine.id.clone(),
        method,
        path: path.to_owned(),
        source,
    })
}

async fn fetch(
    route: &RelayClient,
    machine: &ReachableMachine,
    method: &'static str,
    path: &str,
    body: Option<serde_json::Value>,
    limit: usize,
) -> Result<Vec<u8>, MachinesError> {
    route
        .raw_bytes(method, path, body, limit)
        .await
        .map_err(|source| MachinesError::Call {
            machine: machine.id.clone(),
            method,
            path: path.to_owned(),
            source,
        })
}

async fn follow(hub: &Hub, machines: &Machines, agent: WatchedAgent) {
    let mut after = agent.state;
    let mut retry = FIRST_RETRY;
    loop {
        let observation = hub.observe_remote_agent();
        let peer = match machines.reach(&agent.machine.id).await {
            Ok(Some(machine)) => {
                machines
                    .observe(&machine, &agent.thread, Some(after), WATCH_SECONDS)
                    .await
            }
            Ok(None) => Ok((
                PeerAgent {
                    state: AgentState::Failed,
                    result: None,
                    error: Some(format!(
                        "{} is no longer on this Artisan account.",
                        agent.machine.label
                    )),
                },
                Vec::new(),
            )),
            Err(error) => Err(error),
        };
        let (peer, questions) = match peer {
            Ok(observed) => observed,
            Err(error) => {
                tracing::warn!(
                    agent = %agent.agent,
                    machine = %agent.machine.id,
                    thread = %agent.thread,
                    retry_seconds = retry.as_secs(),
                    "following an agent on another machine: {}",
                    diagnostics::chain(&error)
                );
                tokio::time::sleep(retry).await;
                retry = (retry * 2).min(LONGEST_RETRY);
                continue;
            }
        };
        retry = FIRST_RETRY;
        let state = peer.state;
        if state != after || state == AgentState::WaitingForUser {
            match hub
                .remote_agent_moved(&agent.agent, observation, peer, questions)
                .await
            {
                Ok(RemoteMove::Applied) => {}
                Ok(RemoteMove::Superseded) => continue,
                Err(error) => {
                    tracing::error!(
                        agent = %agent.agent,
                        machine = %agent.machine.id,
                        "updating an agent on another machine: {}",
                        diagnostics::chain(&error)
                    );
                    return;
                }
            }
        }
        if state.is_settled() {
            return;
        }
        after = state;
    }
}

impl Enrolled {
    fn watching(&self) -> std::sync::MutexGuard<'_, HashSet<ItemId>> {
        self.watching
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn route(&self, machine: &ReachableMachine) -> Result<RelayClient, MachinesError> {
        let mut routes = self.routes.lock().await;
        if let Some(route) = routes.get(&machine.id) {
            return Ok(route.clone());
        }
        let route = self.dial(machine).await?;
        routes.insert(machine.id.clone(), route.clone());
        Ok(route)
    }

    async fn dial(&self, machine: &ReachableMachine) -> Result<RelayClient, MachinesError> {
        Ok(RelayClient::dial(
            &self.relay_base,
            self.core.account_id(),
            &machine.id,
            machine.enrolled_keys(),
            TicketIssuer::Machine {
                core: self.core.clone(),
                fleet: self.fleet.clone(),
            },
        )
        .await?)
    }

    fn lanes(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<RelayClient>>> {
        self.lanes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn idle_lane(&self, machine: &str) -> Option<RelayClient> {
        self.lanes().get_mut(machine).and_then(Vec::pop)
    }

    fn keep_lane(&self, machine: &str, lane: RelayClient) {
        let mut lanes = self.lanes();
        let idle = lanes.entry(machine.to_owned()).or_default();
        if idle.len() < LANES_KEPT {
            idle.push(lane);
        } else {
            lane.close_all();
        }
    }
}
