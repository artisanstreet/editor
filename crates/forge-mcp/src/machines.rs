use artisan_account::relay_client::{DialRelayError, RelayCallError, RelayClient, TicketIssuer};
use artisan_account::{CoreMachineClient, ReachableMachine, network::NetworkError};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Machines {
    Unenrolled,
    Enrolled(Arc<Enrolled>),
}

#[derive(Debug)]
pub struct Enrolled {
    core: CoreMachineClient,
    relay_base: String,
    routes: tokio::sync::Mutex<HashMap<String, RelayClient>>,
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

impl Machines {
    #[must_use]
    pub fn enrolled(core: CoreMachineClient, relay_base: String) -> Self {
        Self::Enrolled(Arc::new(Enrolled {
            core,
            relay_base,
            routes: tokio::sync::Mutex::new(HashMap::new()),
        }))
    }

    pub(crate) async fn list(&self) -> Result<Vec<(ReachableMachine, bool)>, MachinesError> {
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

    pub(crate) async fn resolve(&self, name: &str) -> Result<Option<Target>, MachinesError> {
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

    pub(crate) async fn call<T: serde::de::DeserializeOwned>(
        &self,
        machine: &ReachableMachine,
        method: &'static str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, MachinesError> {
        let Self::Enrolled(enrolled) = self else {
            unreachable!(
                "a remote machine {} resolved on an unenrolled Forge",
                machine.id
            );
        };
        let bytes = enrolled
            .route(machine)
            .await?
            .raw_bytes(method, path, body, ANSWER_LIMIT)
            .await
            .map_err(|source| MachinesError::Call {
                machine: machine.id.clone(),
                method,
                path: path.to_owned(),
                source,
            })?;
        serde_json::from_slice(&bytes).map_err(|source| MachinesError::Decode {
            machine: machine.id.clone(),
            method,
            path: path.to_owned(),
            source,
        })
    }
}

impl Enrolled {
    async fn route(&self, machine: &ReachableMachine) -> Result<RelayClient, MachinesError> {
        let mut routes = self.routes.lock().await;
        if let Some(route) = routes.get(&machine.id) {
            return Ok(route.clone());
        }
        let route = RelayClient::dial(
            &self.relay_base,
            self.core.account_id(),
            &machine.id,
            &machine.key_x,
            TicketIssuer::Machine(self.core.clone()),
        )
        .await?;
        routes.insert(machine.id.clone(), route.clone());
        Ok(route)
    }
}
