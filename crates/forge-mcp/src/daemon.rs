use crate::Tool;
use crate::tools::{CallToolError, approve, forge};
use artisan_api::daemon::board::Condition;
use artisan_api::daemon::control::{Manage, Report, WatchRequest};
use artisan_api::daemon::workspace::Request;
use artisan_api::{ItemId, ProjectId, Thread, Timestamp};
use forge_runs::{Hub, Refused, SpawnAgent};
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "daemon_task",
            description: "Delegate a scoped task to one project on this computer. Use list_projects to find its exact ID. Include only the necessary brief. The result comes back here automatically.",
            properties: || {
                json!({
                    "project":{"type":"string","description":"An existing project ID"},
                    "task":{"type":"string","minLength":1,"maxLength":120},
                    "prompt":{"type":"string","minLength":1,"maxLength":16384}
                })
            },
            required: &["project", "task", "prompt"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "daemon_watch",
            description: "List, set, reschedule or remove this conversation’s watches and reminders. Use only for an explicit user request. For a reminder or deferral give minutes from now. For GitHub checks and reviews the user will be asked to approve access.",
            properties: || {
                json!({
                    "action":{"type":"string","enum":["list","remind","tests","checks","reviews","defer","remove"]},
                    "purpose":{"type":"string","maxLength":300,"description":"Short purpose or exact reminder text"},
                    "minutes":{"type":"integer","minimum":1,"maximum":527_040},
                    "id":{"type":"string","description":"Existing watch ID for defer or remove"}
                })
            },
            required: &["action"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "daemon_workspace",
            description: "Keep project notes, plans, evidence and drafts outside the repository. List names, read, write or delete a note. Read existing content before replacing it. Names are lowercase letters, digits and dashes. Never store secrets. Keep durable facts in shared Artisan memory.",
            properties: || {
                json!({
                    "action":{"type":"string","enum":["list","read","write","delete"]},
                    "name":{"type":"string","minLength":1,"maxLength":64},
                    "text":{"type":"string","maxLength":32768}
                })
            },
            required: &["action"],
            output_schema: None,
            read_only: false,
            destructive: true,
        },
    ]
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Watch {
    List,
    Tests { purpose: String },
    Checks { purpose: String },
    Reviews { purpose: String },
    Remind { purpose: String, minutes: u32 },
    Defer { id: ItemId, minutes: u32 },
    Remove { id: ItemId },
}

impl Watch {
    fn request(self, now: Timestamp) -> WatchRequest {
        let at = |minutes: u32| now.saturating_add(i64::from(minutes) * 60_000);
        match self {
            Self::List => WatchRequest::List,
            Self::Tests { purpose } => WatchRequest::Add {
                purpose,
                condition: Condition::Tests,
            },
            Self::Checks { purpose } => WatchRequest::Add {
                purpose,
                condition: Condition::Checks,
            },
            Self::Reviews { purpose } => WatchRequest::Add {
                purpose,
                condition: Condition::Reviews,
            },
            Self::Remind { purpose, minutes } => WatchRequest::Add {
                purpose,
                condition: Condition::Reminder { at: at(minutes) },
            },
            Self::Defer { id, minutes } => WatchRequest::Defer {
                id,
                at: at(minutes),
            },
            Self::Remove { id } => WatchRequest::Remove { id },
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delegate {
    project: ProjectId,
    task: String,
    prompt: String,
}

fn decode<T: serde::de::DeserializeOwned>(arguments: &Value) -> Result<T, CallToolError> {
    serde_json::from_value(arguments.clone())
        .map_err(|error| Refused(format!("Check the arguments. {error}")).into())
}

async fn manage(hub: &Hub, request: Manage) -> Result<Value, CallToolError> {
    let response = hub
        .manage_daemon(request)
        .await
        .map_err(forge("manage Daemon"))?;
    if let Report::Refused { reason } = response {
        return Err(Refused(reason.to_string()).into());
    }
    Ok(json!(response))
}

pub(crate) async fn call(
    hub: &Hub,
    thread: &Thread,
    name: &str,
    arguments: &Value,
) -> Result<Option<Value>, CallToolError> {
    if !matches!(name, "daemon_workspace" | "daemon_watch" | "daemon_task") {
        return Ok(None);
    }
    let store = hub.store();
    if !thread.is_daemon()
        || store
            .setting(artisan_api::daemon::ENABLED)
            .await
            .map_err(forge("check Daemon mode"))?
            != Some(Value::Bool(true))
    {
        return Err(Refused("Open a Daemon conversation to use this tool.".into()).into());
    }
    let project = thread.project_id.clone();
    let result = match name {
        "daemon_workspace" => {
            let request: Request = decode(arguments)?;
            match &request {
                Request::Clear => {
                    return Err(
                        Refused("Clear the entire workspace in Daemon settings.".into()).into(),
                    );
                }
                Request::Delete { name: note } => {
                    approve(
                        hub,
                        &thread.id,
                        name,
                        format!("Delete the workspace note “{}”?", note.as_str()),
                    )
                    .await?;
                }
                Request::List | Request::Read { .. } | Request::Write { .. } => {}
            }
            manage(hub, Manage::Workspace { project, request }).await?
        }
        "daemon_watch" => {
            let watch: Watch = decode(arguments)?;
            if matches!(watch, Watch::Checks { .. } | Watch::Reviews { .. }) {
                approve(hub,&thread.id,name,"Allow recurring read-only checks of this branch’s GitHub pull request on this computer?".into()).await?;
            }
            manage(
                hub,
                Manage::Watch {
                    project,
                    request: watch.request(store.now()),
                },
            )
            .await?
        }
        "daemon_task" => {
            let Delegate {
                project: target,
                task,
                prompt,
            } = decode(arguments)?;
            if target.is_scratch()
                || !project.is_scratch() && project != target
                || task.trim().is_empty()
                || prompt.trim().is_empty()
                || task.len() > 480
                || prompt.len() > 65_536
            {
                return Err(
                    Refused("Give a brief and an available project in scope.".to_owned()).into(),
                );
            }
            let child = hub
                .daemon_task(
                    &thread.id,
                    target,
                    SpawnAgent {
                        task,
                        prompt,
                        background: true,
                        ..SpawnAgent::default()
                    },
                )
                .await
                .map_err(forge("delegate to the project"))?;
            json!({"agent":child.agent,"thread":child.thread,"task":child.task,"state":child.state})
        }
        _ => unreachable!("invariant: Daemon tool {name} was matched before decoding"),
    };
    Ok(Some(result))
}
