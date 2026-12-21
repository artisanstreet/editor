use crate::machines::Machines;
use crate::tools::{CallToolError, forge};
use artisan_account::ReachableMachine;
use artisan_api::daemon::relay::{Brief, Destination, Reply};
use artisan_api::{AgentState, SenderMachine, Thread};
use forge_runs::{AgentInfo, Hub, Refused, RemoteAgent, WatchedAgent};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::task::JoinSet;

async fn available(
    machines: Machines,
    peer: ReachableMachine,
) -> (String, Option<Vec<Destination>>) {
    let query = machines.call(&peer, "GET", "/daemon/projects", None);
    let projects = match tokio::time::timeout(Duration::from_secs(6), query).await {
        Ok(Ok(projects)) => Some(projects),
        Ok(Err(error)) => {
            tracing::warn!(machine=%peer.id, "finding projects: {}", diagnostics::chain(&error));
            None
        }
        Err(error) => {
            tracing::warn!(machine=%peer.id, "finding projects: {error}");
            None
        }
    };
    (peer.id, projects)
}

pub(super) async fn projects(hub: &Hub, machines: &Machines) -> Result<Value, CallToolError> {
    let local = hub
        .daemon_projects()
        .await
        .map_err(forge("find available projects"))?;
    let mut destinations = vec![json!({"host":"here", "projects":local})];
    let peers = match machines.others().await {
        Ok(peers) => peers,
        Err(error) => {
            tracing::warn!(
                "finding connected computers: {}",
                diagnostics::chain(&error)
            );
            return Ok(json!({"destinations":destinations,"discovery":"local_only"}));
        }
    };
    let mut pending = JoinSet::new();
    for peer in peers {
        pending.spawn(available(machines.clone(), peer));
    }
    let mut unavailable = Vec::new();
    let mut found = pending.join_all().await;
    found.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for (host, result) in found {
        match result {
            Some(projects) if !projects.is_empty() => {
                destinations.push(json!({"host":host,"projects":projects}));
            }
            Some(_) => {}
            None => unavailable.push(host),
        }
    }
    Ok(json!({"destinations":destinations,"unavailable":unavailable}))
}

pub(super) async fn delegate(
    hub: &Hub,
    machines: &Machines,
    thread: &Thread,
    host: &str,
    brief: Brief,
) -> Result<AgentInfo, CallToolError> {
    let peer = machines.reach(host).await?.ok_or_else(|| {
        Refused(
            "That computer is unavailable. Check daemon_projects before choosing a destination."
                .into(),
        )
    })?;
    let _reservation = hub
        .reserve_remote_spawn(&thread.id)
        .await
        .map_err(forge("reserve a worker"))?;
    let reply: Reply = machines
        .call(&peer, "POST", "/daemon/tasks", Some(json!(&brief)))
        .await?;
    let (child, config) = match reply {
        Reply::Refused { reason } => return Err(Refused(reason.to_string()).into()),
        Reply::Started { thread, config } => (thread, *config),
    };
    let machine = SenderMachine {
        id: peer.id,
        label: peer.label,
    };
    let info = hub
        .track_remote_agent(
            &thread.id,
            RemoteAgent {
                machine: machine.clone(),
                thread: child.clone(),
                task: brief.task,
                prompt: brief.prompt,
                config,
                background: true,
            },
        )
        .await
        .map_err(forge("track the delegated task"))?;
    machines.follow(
        hub,
        WatchedAgent {
            agent: info.agent.clone(),
            machine,
            thread: child,
            state: AgentState::Working,
        },
    );
    Ok(info)
}
