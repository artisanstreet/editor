use crate::format;
use crate::machines::{Machines, Target};
use crate::tools::{CallToolError, args, editor_hosts};
use artisan_account::ReachableMachine;
use artisan_api::{
    AgentQuestion, AgentState, CreateThread, Item, ItemId, PeerAgent, PeerMessage, PeerRead,
    Project, ProjectId, Sender, SenderMachine, Thread, ThreadId,
};
use forge_runs::{
    AgentChild, AgentInfo, GivenAnswer, Hub, RemoteAgent, RemoteObservation, WatchedAgent,
    error::Refused,
};
use serde::Deserialize;
use serde_json::Value;

type Result<T> = std::result::Result<T, CallToolError>;

const THREAD_LINK: &str = "artisan://thread/";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ThreadRef {
    Local(ThreadId),
    OnMachine { machine: String, thread: ThreadId },
}

pub(crate) fn thread_ref(value: &str) -> ThreadRef {
    let trimmed = value.trim();
    match trimmed
        .strip_prefix(THREAD_LINK)
        .map(|rest| rest.trim_end_matches('/').split('/').collect::<Vec<_>>())
        .as_deref()
    {
        Some([machine, thread]) if !machine.is_empty() && !thread.is_empty() => {
            ThreadRef::OnMachine {
                machine: (*machine).to_owned(),
                thread: ThreadId::from(*thread),
            }
        }
        Some([.., thread]) => ThreadRef::Local(ThreadId::from(*thread)),
        Some([]) | None => ThreadRef::Local(ThreadId::from(trimmed)),
    }
}

pub(crate) fn thread_link(machine: &str, thread: &ThreadId) -> String {
    format!("{THREAD_LINK}{machine}/{thread}")
}

pub(crate) async fn call(
    hub: &Hub,
    machines: &Machines,
    caller: &ThreadId,
    name: &str,
    arguments: &mut Value,
) -> Result<Option<String>> {
    match name {
        "list_hosts" => list_hosts(machines).await,
        "create_thread" => {
            let host = take_string(arguments, "host").ok_or_else(|| {
                Refused("Name the machine with `host`; list_hosts shows them.".to_owned())
            })?;
            match resolve(hub, machines, &host).await? {
                Target::Here => Ok(None),
                Target::There(machine) => {
                    create_there(hub, machines, caller, &machine, arguments.take())
                        .await
                        .map(Some)
                }
            }
        }
        "spawn_agent" => {
            let host = take_string(arguments, "host").ok_or_else(|| {
                Refused("Name the machine with `host`; list_hosts shows them.".to_owned())
            })?;
            match resolve(hub, machines, &host).await? {
                Target::Here => Ok(None),
                Target::There(machine) => {
                    spawn_there(hub, machines, caller, &machine, arguments.take())
                        .await
                        .map(Some)
                }
            }
        }
        "message_agent" | "answer_agent" | "read_agent" | "cancel_agent" => {
            agent_there(hub, machines, caller, name, arguments).await
        }
        "message_thread" => {
            let Some(ThreadRef::OnMachine { machine, thread }) = arguments
                .get("thread")
                .and_then(Value::as_str)
                .map(thread_ref)
            else {
                return Ok(None);
            };
            match resolve(hub, machines, &machine).await? {
                Target::Here => {
                    arguments["thread"] = Value::String(thread.to_string());
                    Ok(None)
                }
                Target::There(machine) => {
                    let mut arguments = arguments.take();
                    if let Some(object) = arguments.as_object_mut() {
                        object.remove("thread");
                    }
                    let message = MessageThere::parse(arguments, &machine)?;
                    message_there(hub, machines, caller, &machine, &thread, message)
                        .await
                        .map(Some)
                }
            }
        }
        "read_thread" => {
            let Some(ThreadRef::OnMachine { machine, thread }) = arguments
                .get("thread")
                .and_then(Value::as_str)
                .map(thread_ref)
            else {
                return Ok(None);
            };
            match resolve(hub, machines, &machine).await? {
                Target::Here => {
                    arguments["thread"] = Value::String(thread.to_string());
                    Ok(None)
                }
                Target::There(machine) => read_there(machines, &machine, &thread, arguments.take())
                    .await
                    .map(Some),
            }
        }
        _ => Ok(None),
    }
}

async fn agent_there(
    hub: &Hub,
    machines: &Machines,
    caller: &ThreadId,
    name: &str,
    arguments: &mut Value,
) -> Result<Option<String>> {
    let Some(agent) = arguments.get("agent").and_then(Value::as_str) else {
        return Ok(None);
    };
    let (agent, child) =
        hub.agent_child(caller, agent)
            .await
            .map_err(|source| CallToolError::Forge {
                step: "find the agent",
                source: Box::new(forge_runs::AgentQueryError::Lookup(source).into()),
            })?;
    let AgentChild::There { machine, thread } = child else {
        return Ok(None);
    };
    let reachable = machines.reach(&machine.id).await?.ok_or_else(|| {
        Refused(format!(
            "{} is no longer on this Artisan account.",
            machine.label
        ))
    })?;
    let mut arguments = arguments.take();
    if let Some(object) = arguments.as_object_mut() {
        object.remove("agent");
    }
    match name {
        "message_agent" => {
            let message = MessageThere::parse(arguments, &reachable)?;
            message_there(hub, machines, caller, &reachable, &thread, message).await?;
            let observation = hub.observe_remote_agent();
            moved(hub, &agent, observation, working(), Vec::new()).await?;
            machines.follow(
                hub,
                WatchedAgent {
                    agent: agent.clone(),
                    machine,
                    thread,
                    state: AgentState::Working,
                },
            );
            Ok(Some(format!(
                "Sent to {}",
                format::agent(&agent_status(hub, caller, &agent).await?)
            )))
        }
        "answer_agent" => {
            let answer: AnswerThere = args(arguments)?;
            let question = ItemId::from(answer.question.as_str());
            let asked = machines
                .questions(&reachable, &thread)
                .await?
                .into_iter()
                .find(|asked| asked.id == question)
                .ok_or_else(|| {
                    Refused(format!(
                        "That agent has no open question {question}. It was answered or the agent moved on; use message_agent to tell it something."
                    ))
                })?;
            let answers = forge_runs::chosen_answers(&asked, answer.answers)?;
            machines.answer(&reachable, &question, answers).await?;
            let observation = hub.observe_remote_agent();
            let (now, questions) = machines.observe(&reachable, &thread, None, 0).await?;
            moved(hub, &agent, observation, now, questions).await?;
            Ok(Some(format!(
                "Answered {}",
                format::agent(&agent_status(hub, caller, &agent).await?)
            )))
        }
        "read_agent" => read_there(machines, &reachable, &thread, arguments)
            .await
            .map(Some),
        _ => {
            let () = machines
                .call(
                    &reachable,
                    "POST",
                    &format!("/threads/{thread}/cancel"),
                    None,
                )
                .await?;
            let observation = hub.observe_remote_agent();
            let (now, questions) = machines.observe(&reachable, &thread, None, 0).await?;
            moved(hub, &agent, observation, now, questions).await?;
            Ok(Some(format::agent(
                &agent_status(hub, caller, &agent).await?,
            )))
        }
    }
}

fn take_string(arguments: &mut Value, field: &str) -> Option<String> {
    arguments
        .as_object_mut()
        .and_then(|object| object.remove(field))
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|value| !value.trim().is_empty())
}

const HERE: &str = "here";

pub(crate) async fn resolve(hub: &Hub, machines: &Machines, host: &str) -> Result<Target> {
    if host.trim().eq_ignore_ascii_case(HERE) {
        return Ok(Target::Here);
    }
    match machines {
        Machines::Unenrolled => paired_host(hub, host).await,
        Machines::Enrolled(_) => machines.resolve(host).await?.ok_or_else(|| {
            Refused(format!(
                "No machine on this account is called {host}; list_hosts shows them."
            ))
            .into()
        }),
    }
}

async fn paired_host(hub: &Hub, host: &str) -> Result<Target> {
    let wanted = host.trim();
    let named = editor_hosts(hub)
        .await?
        .into_iter()
        .find(|paired| paired.id == wanted || paired.name.eq_ignore_ascii_case(wanted));
    match named {
        Some(paired) if paired.is_caller => Ok(Target::Here),
        Some(paired) => Err(Refused(format!(
            "{} is paired with the Editor, but this machine isn't on an Artisan account, so its agents can't reach other machines. Run `ae account login` here and on {} to put both on the account.",
            paired.name, paired.name
        ))
        .into()),
        None => Err(Refused(format!(
            "No host is called {wanted}; list_hosts shows them."
        ))
        .into()),
    }
}

async fn list_hosts(machines: &Machines) -> Result<Option<String>> {
    if matches!(machines, Machines::Unenrolled) {
        return Ok(None);
    }
    let lines: Vec<String> = machines
        .list()
        .await?
        .into_iter()
        .map(|(machine, here)| {
            format!(
                "- **{}**{} `{}`",
                machine.label,
                if here {
                    " · this thread's machine"
                } else {
                    ""
                },
                machine.id,
            )
        })
        .collect();
    Ok(Some(if lines.is_empty() {
        "No machines.".to_owned()
    } else {
        lines.join("\n")
    }))
}

async fn here(machines: &Machines) -> Result<SenderMachine> {
    machines
        .list()
        .await?
        .into_iter()
        .find_map(|(machine, here)| {
            here.then_some(SenderMachine {
                id: machine.id,
                label: machine.label,
            })
        })
        .ok_or_else(|| {
            Refused("This machine is no longer active on its Artisan account.".to_owned()).into()
        })
}

async fn sender(hub: &Hub, machines: &Machines, caller: &ThreadId) -> Result<Sender> {
    let thread = caller_thread(hub, caller).await?;
    Ok(Sender {
        thread: thread.id,
        engine: thread.config.engine,
        title: thread.title,
        machine: Some(here(machines).await?),
    })
}

async fn caller_thread(hub: &Hub, caller: &ThreadId) -> Result<Thread> {
    hub.store()
        .thread(caller)
        .await
        .map_err(|source| CallToolError::Forge {
            step: "load this thread",
            source: Box::new(source.into()),
        })?
        .ok_or_else(|| CallToolError::Vanished {
            thread: caller.clone(),
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateThere {
    title: String,
    #[serde(default)]
    prompt: String,
    project: Option<String>,
}

async fn create_there(
    hub: &Hub,
    machines: &Machines,
    caller: &ThreadId,
    machine: &ReachableMachine,
    arguments: Value,
) -> Result<String> {
    let create: CreateThere = serde_json::from_value(arguments).map_err(|error| {
        Refused(format!(
            "On {} the thread starts with this thread's engine, model and settings; give only title, prompt and project ({error}).",
            machine.label
        ))
    })?;
    let from = caller_thread(hub, caller).await?;
    let project = project_there(hub, machines, machine, &from, create.project.as_deref()).await?;
    let thread: Thread = machines
        .call(
            machine,
            "POST",
            "/threads",
            Some(
                serde_json::to_value(CreateThread {
                    id: ThreadId::new(),
                    project_id: project,
                    config: from.config.clone(),
                    title: Some(create.title.clone()),
                    parent_thread_id: None,
                    spawned_by: None,
                })
                .expect("invariant: a new thread request always encodes as JSON"),
            ),
        )
        .await?;
    if !create.prompt.trim().is_empty() {
        let _delivered: Item = machines
            .call(
                machine,
                "POST",
                &format!("/threads/{}/peer-messages", thread.id),
                Some(
                    serde_json::to_value(PeerMessage {
                        id: ItemId::new(),
                        text: create.prompt,
                        sender: sender(hub, machines, caller).await?,
                    })
                    .expect("invariant: a peer message always encodes as JSON"),
                ),
            )
            .await?;
    }
    Ok(format!(
        "Started **{}** on {}: {}",
        create.title,
        machine.label,
        thread_link(&machine.id, &thread.id)
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpawnThere {
    task: String,
    prompt: String,
    #[serde(default)]
    background: bool,
    project: Option<String>,
}

async fn spawn_there(
    hub: &Hub,
    machines: &Machines,
    caller: &ThreadId,
    machine: &ReachableMachine,
    arguments: Value,
) -> Result<String> {
    let spawn: SpawnThere = serde_json::from_value(arguments).map_err(|error| {
        Refused(format!(
            "On {} the agent runs with this thread's engine, model and settings; give only task, prompt, background and project ({error}).",
            machine.label
        ))
    })?;
    if spawn.task.trim().is_empty() || spawn.prompt.trim().is_empty() {
        return Err(Refused("An agent needs a task and a prompt.".to_owned()).into());
    }
    let from = caller_thread(hub, caller).await?;
    let project = project_there(hub, machines, machine, &from, spawn.project.as_deref()).await?;
    let _reservation = hub
        .reserve_remote_spawn(caller)
        .await
        .map_err(crate::tools::forge("reserve a remote agent slot"))?;
    let thread: Thread = machines
        .call(
            machine,
            "POST",
            "/threads",
            Some(
                serde_json::to_value(CreateThread {
                    id: ThreadId::new(),
                    project_id: project,
                    config: from.config.clone(),
                    title: Some(spawn.task.clone()),
                    parent_thread_id: None,
                    spawned_by: None,
                })
                .expect("invariant: a new thread request always encodes as JSON"),
            ),
        )
        .await?;
    let sender = sender(hub, machines, caller).await?;
    let _delivered: Item = machines
        .call(
            machine,
            "POST",
            &format!("/threads/{}/peer-messages", thread.id),
            Some(
                serde_json::to_value(PeerMessage {
                    id: ItemId::new(),
                    text: spawn.prompt.clone(),
                    sender,
                })
                .expect("invariant: a peer message always encodes as JSON"),
            ),
        )
        .await?;
    let there = SenderMachine {
        id: machine.id.clone(),
        label: machine.label.clone(),
    };
    let info = hub
        .track_remote_agent(
            caller,
            RemoteAgent {
                machine: there.clone(),
                thread: thread.id.clone(),
                task: spawn.task,
                prompt: spawn.prompt,
                config: from.config,
                background: spawn.background,
            },
        )
        .await
        .map_err(|source| CallToolError::Forge {
            step: "record the agent on another machine",
            source: Box::new(source.into()),
        })?;
    machines.follow(
        hub,
        WatchedAgent {
            agent: info.agent.clone(),
            machine: there,
            thread: thread.id,
            state: AgentState::Working,
        },
    );
    let mut out = format!("Started {}", format::agent(&info));
    out.push_str(if spawn.background {
        "\nIts result arrives as a message when it finishes."
    } else {
        "\nWait for it with wait_for_agents."
    });
    Ok(out)
}

const fn working() -> PeerAgent {
    PeerAgent {
        state: AgentState::Working,
        result: None,
        error: None,
    }
}

async fn moved(
    hub: &Hub,
    agent: &ItemId,
    observation: RemoteObservation,
    peer: PeerAgent,
    questions: Vec<AgentQuestion>,
) -> Result<()> {
    hub.remote_agent_moved(agent, observation, peer, questions)
        .await
        .map(drop)
        .map_err(|source| CallToolError::Forge {
            step: "update the agent on another machine",
            source: Box::new(source.into()),
        })
}

async fn agent_status(hub: &Hub, caller: &ThreadId, agent: &ItemId) -> Result<AgentInfo> {
    hub.agent_status(caller, agent.as_str())
        .await
        .map_err(|source| CallToolError::Forge {
            step: "read the agent",
            source: Box::new(source.into()),
        })
}

async fn project_there(
    hub: &Hub,
    machines: &Machines,
    machine: &ReachableMachine,
    from: &Thread,
    asked: Option<&str>,
) -> Result<ProjectId> {
    let wanted = match asked {
        Some(project) => project.to_owned(),
        None => hub
            .store()
            .project(&from.project_id)
            .await
            .map_err(|source| CallToolError::Forge {
                step: "load this thread's project",
                source: Box::new(source.into()),
            })?
            .map_or_else(|| from.project_id.to_string(), |Project { name, .. }| name),
    };
    let projects: artisan_api::PeerProjects = machines
        .call(
            machine,
            "GET",
            "/state?compact=true&projects_only=true",
            None,
        )
        .await?;
    pick_project(&projects.projects, &wanted).ok_or_else(|| {
        let names: Vec<&str> = projects
            .projects
            .iter()
            .filter(|project| !project.removed)
            .map(|project| project.name.as_str())
            .collect();
        Refused(format!(
            "{} has no project {wanted}; it has {}. Name one with `project`.",
            machine.label,
            names.join(", ")
        ))
        .into()
    })
}

fn pick_project(projects: &[artisan_api::PeerProject], wanted: &str) -> Option<ProjectId> {
    let wanted = wanted.trim();
    projects
        .iter()
        .filter(|project| !project.removed)
        .find(|project| project.id.as_str() == wanted || project.name.eq_ignore_ascii_case(wanted))
        .map(|project| project.id.clone())
}

#[derive(Deserialize)]
struct AnswerThere {
    question: String,
    answers: Vec<Option<GivenAnswer>>,
}

struct MessageThere {
    text: String,
}

impl MessageThere {
    fn parse(arguments: Value, machine: &ReachableMachine) -> Result<Self> {
        #[derive(Deserialize)]
        struct Message {
            text: String,
            #[serde(default)]
            images: Vec<String>,
            #[serde(default)]
            interrupt: bool,
        }
        let message: Message = args(arguments)?;
        if message.images.is_empty() && !message.interrupt {
            return Ok(Self { text: message.text });
        }
        Err(Refused(format!(
            "A thread on {} takes text only: leave out images and interrupt.",
            machine.label
        ))
        .into())
    }
}

async fn message_there(
    hub: &Hub,
    machines: &Machines,
    caller: &ThreadId,
    machine: &ReachableMachine,
    thread: &ThreadId,
    message: MessageThere,
) -> Result<String> {
    let _delivered: Item = machines
        .call(
            machine,
            "POST",
            &format!("/threads/{thread}/peer-messages"),
            Some(
                serde_json::to_value(PeerMessage {
                    id: ItemId::new(),
                    text: message.text,
                    sender: sender(hub, machines, caller).await?,
                })
                .expect("invariant: a peer message always encodes as JSON"),
            ),
        )
        .await?;
    Ok(format!(
        "Sent to {} on {}",
        thread_link(&machine.id, thread),
        machine.label
    ))
}

async fn read_there(
    machines: &Machines,
    machine: &ReachableMachine,
    thread: &ThreadId,
    mut arguments: Value,
) -> Result<String> {
    if let Some(object) = arguments.as_object_mut() {
        object.remove("thread");
    }
    let read: PeerRead = machines
        .call(
            machine,
            "POST",
            &format!("/threads/{thread}/read"),
            Some(arguments),
        )
        .await?;
    Ok(read.text)
}
