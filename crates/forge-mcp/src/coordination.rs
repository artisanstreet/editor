use crate::awareness::{AwarenessError, nullable, object, optional_record_schema, record_schema};
use crate::forge::{self, ForgeError};
use crate::server::Failure;
use crate::{Tool, awareness};
use artisan_api::ThreadId;
use forge_runs::Hub;
use forge_store::coordination::{
    Content, Intent, MessageState, Query, Record, Update, WatchState, WorkState,
};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum ListRecordsError {
    #[error("list a page of coordination records")]
    Forge(#[source] forge_store::coordination::CoordinationListError),
    #[error("read the next page's cursor")]
    Cursor(#[source] serde_json::Error),
}

impl ListRecordsError {
    pub(crate) fn failure(&self) -> Failure<'_> {
        match self {
            Self::Forge(source) => forge::coordination(&source.cause, self),
            Self::Cursor(_) => Failure::Broken,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoordinationError {
    #[error("read {field}")]
    Arguments {
        field: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("{field} is required")]
    Missing { field: &'static str },
    #[error("{step}")]
    Forge {
        step: &'static str,
        #[source]
        source: Box<ForgeError>,
    },
    #[error("read the cursor")]
    Cursor(#[source] serde_json::Error),
    #[error("list the coordination records")]
    Records(#[source] ListRecordsError),
    #[error("resolve the scope or worker")]
    Discovery(#[source] AwarenessError),
    #[error("thread {thread} must publish work first")]
    NoWork { thread: ThreadId },
}

impl CoordinationError {
    pub(crate) fn failure(&self) -> Failure<'_> {
        match self {
            Self::Forge { source, .. } => source.failure(),
            Self::Records(error) => error.failure(),
            Self::Discovery(error) => error.failure(),
            Self::Arguments { .. }
            | Self::Missing { .. }
            | Self::Cursor(_)
            | Self::NoWork { .. } => Failure::Broken,
        }
    }
}

type Result<T, E = CoordinationError> = std::result::Result<T, E>;

fn forge<E: Into<ForgeError>>(step: &'static str) -> impl FnOnce(E) -> CoordinationError {
    move |source| CoordinationError::Forge {
        step,
        source: Box::new(source.into()),
    }
}

fn field<T: serde::de::DeserializeOwned>(
    args: &Value,
    name: &'static str,
    default: Option<Value>,
) -> Result<T> {
    let value = args
        .get(name)
        .cloned()
        .or(default)
        .ok_or(CoordinationError::Missing { field: name })?;
    serde_json::from_value(value).map_err(|source| CoordinationError::Arguments {
        field: name,
        source,
    })
}

fn record_output() -> Value {
    object(&["record"], json!({"record":record_schema()}))
}

fn work_output() -> Value {
    object(
        &["thread", "published", "record", "dependencies"],
        json!({"thread":{"type":"string"},"published":{"type":"boolean"},"record":optional_record_schema(),"dependencies":{"type":"array","items":object(&["thread","ready","revision","state"], json!({"thread":{"type":"string"},"ready":{"type":"boolean"},"revision":nullable("integer"),"state":nullable("string")}))}}),
    )
}

fn messages_output() -> Value {
    object(
        &["records", "next_cursor", "event_cursor"],
        json!({"records":{"type":"array","items":record_schema()},"next_cursor":nullable("string"),"event_cursor":{"type":"integer","minimum":0}}),
    )
}

fn found_record_output() -> Value {
    object(&["record"], json!({"record":optional_record_schema()}))
}

fn message_output() -> Value {
    object(
        &["record", "delivery_is_not_agreement"],
        json!({"record":record_schema(),"delivery_is_not_agreement":{"const":true}}),
    )
}

fn wait_output() -> Value {
    object(
        &["terminal", "record", "timed_out"],
        json!({"terminal":{"type":"boolean"},"record":record_schema(),"timed_out":{"type":"boolean"}}),
    )
}

fn events_output() -> Value {
    object(
        &["next_cursor", "changes"],
        json!({"next_cursor":{"type":"integer","minimum":0},"changes":{"type":"array","items":object(&["seq","record_id","owner","project","kind","revision","created_at"], json!({"seq":{"type":"integer","minimum":0},"record_id":{"type":"string"},"owner":{"type":"string"},"project":{"type":"string"},"kind":{"type":"string"},"revision":{"type":"integer"},"created_at":{"type":"integer"}}))}}),
    )
}

pub(crate) fn resource_schema() -> Value {
    json!({"type":"array","maxItems":64,"items":{"oneOf":[{"type":"object","properties":{"kind":{"const":"path"},"worktree":{"type":"string","description":"Absolute checkout root on this Forge host."},"path":{"type":"string","description":"Absolute path or path relative to that worktree."},"recursive":{"type":"boolean","default":false}},"required":["kind","worktree","path"],"additionalProperties":false},{"type":"object","properties":{"kind":{"const":"named"},"namespace":{"type":"string","description":"For example build, deployment, browser, or port."},"key":{"type":"string","description":"Stable shared resource identity on this Forge."}},"required":["kind","namespace","key"],"additionalProperties":false}]}})
}

fn record_properties() -> Value {
    json!({"id":{"type":"string"},"revision":{"type":"integer","minimum":1}})
}
pub(crate) fn tools() -> Vec<Tool> {
    vec![
        awareness::tool(
            "publish_work",
            "Publish this worker's objective, exact worktree, intended resources, dependencies, state, validation evidence, and handoff summary. Use at task start and when scope or readiness changes. Advisory only; updates require the revision from get_work.",
            || json!({"objective":{"type":"string","maxLength":4096},"worktree":{"type":"string"},"state":{"type":"string","enum":["running","waiting","blocked","completed","failed","cancelled"]},"resources":resource_schema(),"dependencies":{"type":"array","items":{"type":"string"},"maxItems":64,"description":"Other thread IDs with published work; cycles are rejected."},"summary":{"type":"string","maxLength":8192},"evidence":{"type":"array","items":{"type":"string"},"maxItems":32},"revision":{"type":"integer","minimum":0}}),
            &["objective", "worktree", "state"],
            record_output,
            false,
        ),
        awareness::tool(
            "get_work",
            "Inspect a worker's published scope, dependency readiness, validation evidence, and current revision. Missing published work is reported explicitly. Defaults to this thread.",
            || json!({"thread":{"type":"string"}}),
            &[],
            work_output,
            true,
        ),
        awareness::tool(
            "send_coordination_message",
            "Send a peer worker a boundary, dependency, handoff, or information request and track its acknowledgment separately from delivery. Starts or steers the recipient's thread. Use id to retry an existing prepared request without duplicating delivery.",
            || json!({"recipient":{"type":"string"},"intent":{"type":"string","enum":["information","boundary","dependency","handoff"]},"text":{"type":"string","maxLength":16384},"id":{"type":"string","description":"Retry this existing request; omit to create one."}}),
            &[],
            message_output,
            false,
        ),
        awareness::tool(
            "list_coordination_messages",
            "Read incoming or sent coordination requests and their delivery, acknowledgment, and resolution states. Defaults to this worker's inbox; reading does not acknowledge an agreement.",
            || json!({"direction":{"type":"string","enum":["incoming","sent"],"default":"incoming"},"cursor":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":200}}),
            &[],
            messages_output,
            true,
        ),
        awareness::tool(
            "acknowledge_coordination_message",
            "Acknowledge, resolve, or decline a coordination request addressed to this worker. Records your reply and notifies its sender. Acknowledgment accepts the communication; use the reply to state the exact agreement.",
            || {
                let mut p = record_properties();
                p["state"] = json!({"type":"string","enum":["acknowledged","resolved","declined"]});
                p["reply"] = json!({"type":"string","maxLength":8192});
                p
            },
            &["id", "revision", "state"],
            record_output,
            false,
        ),
        awareness::tool(
            "get_coordination_record",
            "Read a work declaration, coordination request, or watch by stable ID, including its revision for safe updates.",
            || json!({"id":{"type":"string"}}),
            &["id"],
            found_record_output,
            true,
        ),
        awareness::tool(
            "watch_work",
            "Subscribe this thread to another worker's terminal work result. Completion, failure, or cancellation sends a notification even after this turn ends or Forge restarts. Published work is required; after_revision avoids stale completions.",
            || json!({"thread":{"type":"string"},"after_revision":{"type":"integer","minimum":0}}),
            &["thread"],
            record_output,
            false,
        ),
        awareness::tool(
            "cancel_work_watch",
            "Cancel your pending dependency notification without changing the watched worker's work.",
            record_properties,
            &["id", "revision"],
            record_output,
            false,
        ),
        awareness::tool(
            "wait_for_work",
            "Wait briefly for published work to complete, fail, or be cancelled. Returns current readiness on timeout; use watch_work for a durable background notification while doing independent work.",
            || json!({"thread":{"type":"string"},"after_revision":{"type":"integer","minimum":0},"timeout_seconds":{"type":"integer","minimum":0,"maximum":30,"default":20}}),
            &["thread"],
            wait_output,
            true,
        ),
        awareness::tool(
            "list_coordination_events",
            "Read durable coordination changes after an event cursor. Use event_cursor from list_coordination_messages to avoid missing changes between observation and waiting.",
            || json!({"after":{"type":"integer","minimum":0},"scope":{"type":"string","enum":["project","host"]},"project":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":200}}),
            &["after"],
            events_output,
            true,
        ),
    ]
}

pub(crate) async fn all_records(
    hub: &Hub,
    mut query: Query,
) -> Result<Vec<Record>, ListRecordsError> {
    let mut records = Vec::new();
    loop {
        query.limit = 200;
        let page = hub
            .store()
            .coordination_list(query.clone())
            .await
            .map_err(ListRecordsError::Forge)?;
        records.extend(page.records);
        match page.next_cursor {
            Some(cursor) => {
                query.cursor =
                    Some(serde_json::from_str(&cursor).map_err(ListRecordsError::Cursor)?);
            }
            None => break,
        }
    }
    Ok(records)
}

fn string(args: &Value, key: &'static str) -> Result<String> {
    field(args, key, None)
}

fn revision(args: &Value) -> Result<u64> {
    field(args, "revision", None)
}

fn optional<T: serde::de::DeserializeOwned>(args: &Value, name: &'static str) -> Result<Option<T>> {
    field(args, name, Some(Value::Null))
}

async fn send(
    hub: &Hub,
    caller: &ThreadId,
    recipient: ThreadId,
    intent: Intent,
    text: String,
) -> Result<Record> {
    let record = hub
        .store()
        .coordination_put(
            caller.clone(),
            None,
            Content::Message {
                recipient,
                intent,
                text,
                state: MessageState::Prepared,
                reply: None,
                delivery_item: None,
                receipt_revision: 0,
            },
            None,
        )
        .await
        .map_err(forge("prepare the coordination message"))?;
    hub.deliver_coordination_message(caller, record.id)
        .await
        .map_err(forge("deliver the coordination message"))
}

pub(crate) async fn call(
    hub: &Hub,
    caller: &ThreadId,
    name: &str,
    args: Value,
) -> Result<Option<Value>> {
    let value = match name {
        "publish_work" => publish_work(hub, caller, name, args).await?,
        "get_work" => get_work(hub, caller, name, args).await?,
        "list_coordination_messages" => list_messages(hub, caller, name, args).await?,
        "get_coordination_record" => get_record(hub, caller, name, args).await?,
        "cancel_work_watch" => cancel_watch(hub, caller, name, args).await?,
        "send_coordination_message" => send_message(hub, caller, name, args).await?,
        "acknowledge_coordination_message" => acknowledge(hub, caller, name, args).await?,
        "watch_work" => watch(hub, caller, name, args).await?,
        "wait_for_work" => wait(hub, caller, name, args).await?,
        "list_coordination_events" => events(hub, caller, name, args).await?,
        _ => return Ok(None),
    };
    Ok(Some(value))
}

async fn publish_work(hub: &Hub, caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let store = hub.store();
    let value = {
        let content = Content::Work {
            objective: string(&args, "objective")?,
            worktree: string(&args, "worktree")?,
            state: field(&args, "state", None)?,
            resources: field(&args, "resources", Some(json!([])))?,
            dependencies: field(&args, "dependencies", Some(json!([])))?,
            summary: optional::<String>(&args, "summary")?.unwrap_or_default(),
            evidence: field(&args, "evidence", Some(json!([])))?,
        };
        json!({"record":store.coordination_put(caller.clone(),None,content,optional::<u64>(&args, "revision")?).await.map_err(forge("publish the work"))?})
    };
    Ok(value)
}

async fn get_work(hub: &Hub, caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let store = hub.store();
    let value = {
        let thread =
            optional::<String>(&args, "thread")?.map_or_else(|| caller.clone(), ThreadId::from);
        let record = store
            .coordination_get(format!("work:{thread}"))
            .await
            .map_err(forge("load the published work"))?;
        let mut dependencies = Vec::new();
        if let Some(Record {
            content:
                Content::Work {
                    dependencies: targets,
                    ..
                },
            ..
        }) = &record
        {
            for target in targets {
                let work = store
                    .coordination_get(format!("work:{target}"))
                    .await
                    .map_err(forge("load a dependency's published work"))?;
                let ready = work.as_ref().is_some_and(|r| {
                    matches!(
                        r.content,
                        Content::Work {
                            state: WorkState::Completed,
                            ..
                        }
                    )
                });
                dependencies.push(json!({"thread":target,"ready":ready,"revision":work.as_ref().map(|record|record.revision),"state":work.as_ref().and_then(|record|match record.content { Content::Work { state,.. }=>Some(state),Content::Message { .. } | Content::Watch { .. }=>None })}));
            }
        }
        json!({"thread":thread,"published":record.is_some(),"record":record,"dependencies":dependencies})
    };
    Ok(value)
}

async fn list_messages(hub: &Hub, caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let incoming = optional::<String>(&args, "direction")?
        .as_deref()
        .unwrap_or("incoming")
        == "incoming";
    let query = Query {
        project: None,
        kind: Some("message".to_owned()),
        owner: (!incoming).then(|| caller.clone()),
        recipient: incoming.then(|| caller.clone()),
        cursor: optional::<String>(&args, "cursor")?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(CoordinationError::Cursor)?,
        limit: optional::<u64>(&args, "limit")?.unwrap_or(30).clamp(1, 200) as u32,
    };
    let page = hub
        .store()
        .coordination_list(query)
        .await
        .map_err(forge("list the coordination messages"))?;
    Ok(
        json!({"records":page.records,"next_cursor":page.next_cursor,"event_cursor":page.event_cursor}),
    )
}

async fn get_record(hub: &Hub, _caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let store = hub.store();
    let record = store
        .coordination_get(string(&args, "id")?)
        .await
        .map_err(forge("load the coordination record"))?;
    let value = json!({ "record": record });
    Ok(value)
}

async fn cancel_watch(hub: &Hub, caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let update = Update::FinishWatch {
        state: WatchState::Cancelled,
        outcome: "cancelled by subscriber".to_owned(),
    };
    Ok(
        json!({"record":hub.store().coordination_update(caller.clone(),string(&args,"id")?,revision(&args)?,update).await.map_err(forge("cancel the work watch"))?}),
    )
}

async fn send_message(hub: &Hub, caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let value = {
        let record = match optional::<String>(&args, "id")? {
            Some(id) => hub
                .deliver_coordination_message(caller, id)
                .await
                .map_err(forge("deliver the coordination message"))?,
            None => {
                send(
                    hub,
                    caller,
                    awareness::resolve_agent(hub, &string(&args, "recipient")?)
                        .await
                        .map_err(CoordinationError::Discovery)?,
                    field(&args, "intent", Some(json!("information")))?,
                    string(&args, "text")?,
                )
                .await?
            }
        };
        json!({"record":record,"delivery_is_not_agreement":true})
    };
    Ok(value)
}

async fn acknowledge(hub: &Hub, caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let value = {
        json!({"record":hub.acknowledge_coordination(caller,string(&args,"id")?,revision(&args)?,field(&args, "state", None)?,optional::<String>(&args, "reply")?).await.map_err(forge("acknowledge the coordination message"))?})
    };
    Ok(value)
}

async fn watch(hub: &Hub, caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let store = hub.store();
    let value = {
        json!({"record":store.coordination_put(caller.clone(),None,Content::Watch { target:ThreadId::from(string(&args,"thread")?),state:WatchState::Pending,after_revision:optional::<u64>(&args, "after_revision")?.unwrap_or(0),outcome:None },None).await.map_err(forge("record the watch"))?})
    };
    Ok(value)
}

async fn wait(hub: &Hub, _caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let store = hub.store();
    let value = {
        let target = ThreadId::from(string(&args, "thread")?);
        let after = optional::<u64>(&args, "after_revision")?.unwrap_or(0);
        let timeout = optional::<u64>(&args, "timeout_seconds")?
            .unwrap_or(20)
            .min(30);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout);
        loop {
            let work = store
                .coordination_get(format!("work:{target}"))
                .await
                .map_err(forge("load the watched work"))?
                .ok_or_else(|| CoordinationError::NoWork {
                    thread: target.clone(),
                })?;
            let terminal = matches!(&work.content,Content::Work { state,.. } if state.terminal())
                && work.revision > after;
            if terminal || tokio::time::Instant::now() >= deadline {
                break json!({"terminal":terminal,"record":work,"timed_out":!terminal});
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    Ok(value)
}

async fn events(hub: &Hub, caller: &ThreadId, _name: &str, args: Value) -> Result<Value> {
    let store = hub.store();
    let value = {
        let after: u64 = field(&args, "after", None)?;
        let project = awareness::project_scope(
            hub,
            caller,
            optional::<String>(&args, "scope")?.as_deref(),
            optional::<String>(&args, "project")?,
        )
        .await
        .map_err(CoordinationError::Discovery)?;
        let changes = store
            .coordination_changes(
                after,
                project,
                optional::<u64>(&args, "limit")?
                    .unwrap_or(100)
                    .clamp(1, 200) as u32,
            )
            .await
            .map_err(forge("read the coordination events"))?;
        json!({"next_cursor":changes.last().map_or(after,|change|change.seq),"changes":changes})
    };
    Ok(value)
}
