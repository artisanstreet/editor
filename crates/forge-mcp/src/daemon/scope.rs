use crate::remote::{ThreadRef, thread_ref};
use crate::tools::{CallToolError, forge};
use artisan_api::daemon::Role;
use artisan_api::{Item, ItemId, ProjectId, Thread, ThreadId};
use forge_runs::{Hub, Refused};
use serde_json::Value;

pub(crate) fn visible(role: Role, name: &str) -> bool {
    match role {
        Role::Personal => name != "create_thread",
        Role::Project => !matches!(
            name,
            "create_thread"
                | "daemon_projects"
                | "list_requests"
                | "list_settings"
                | "list_hosts"
                | "add_host"
                | "remove_host"
                | "switch_host"
                | "list_projects"
                | "add_project"
                | "remove_project"
        ),
        Role::Drone => matches!(
            name,
            "recall"
                | "memory_history"
                | "search_memories"
                | "search_threads"
                | "grep_threads"
                | "read_thread"
                | "read_thread_item"
                | "get_thread"
                | "get_agent"
                | "read_agent"
                | "find_threads_touching_files"
                | "list_active_agents"
                | "list_active_threads"
                | "list_agents"
                | "list_threads"
                | "list_skills"
        ),
        Role::Stimuli | Role::Summary | Role::Memory => false,
    }
}

fn outside() -> Refused {
    Refused("That reference is outside this project. Ask the personal assistant for cross-project work.".into())
}

async fn check_thread(hub: &Hub, project: &ProjectId, id: &ThreadId) -> Result<(), CallToolError> {
    let target = hub
        .store()
        .thread(id)
        .await
        .map_err(forge("check the referenced thread's project"))?;
    if target.is_some_and(|thread| thread.project_id == *project) {
        Ok(())
    } else {
        Err(outside().into())
    }
}

pub(crate) enum Access<'a> {
    Unrestricted,
    Project(&'a ProjectId),
    ReadItem(Box<Item>),
}

async fn check_reference<'a>(
    hub: &Hub,
    project: &'a ProjectId,
    name: &str,
    args: &Value,
) -> Result<Access<'a>, CallToolError> {
    if let Some(raw) = args.get("thread").and_then(Value::as_str) {
        let ThreadRef::Local(id) = thread_ref(raw) else {
            return Err(outside().into());
        };
        check_thread(hub, project, &id).await?;
    }
    if let Some(item) = args.get("item").and_then(Value::as_str) {
        let target = hub
            .store()
            .item(&ItemId::from(item))
            .await
            .map_err(forge("check the referenced item's project"))?
            .ok_or_else(outside)?;
        check_thread(hub, project, &target.thread_id).await?;
        if name == "read_thread_item" {
            return Ok(Access::ReadItem(Box::new(target)));
        }
    }
    Ok(Access::Project(project))
}

pub(crate) async fn restrict<'a>(
    hub: &Hub,
    thread: &'a Thread,
    name: &str,
    args: &mut Value,
) -> Result<Access<'a>, CallToolError> {
    let Some(role) = thread.daemon_role() else {
        return Ok(Access::Unrestricted);
    };
    if !visible(role, name) {
        return Err(Refused(
            "This tool is unavailable here. Report back to the personal assistant.".into(),
        )
        .into());
    }
    if name == "spawn_agent" && args.get("host").and_then(Value::as_str) != Some("here") {
        return Err(Refused("Use daemon_task to delegate to another project.".into()).into());
    }
    if role == Role::Personal {
        return Ok(Access::Unrestricted);
    }
    let project = &thread.project_id;
    match name {
        "get_setting" | "set_setting"
            if args.get("key").and_then(Value::as_str) == Some(artisan_api::daemon::PROFILE) =>
        {
            return Err(outside().into());
        }
        "search_threads"
        | "grep_threads"
        | "find_threads_touching_files"
        | "list_threads"
        | "list_active_threads"
        | "list_agents"
        | "list_active_agents" => {
            if let Some(fields) = args.as_object_mut() {
                if fields
                    .get("project")
                    .and_then(Value::as_str)
                    .is_some_and(|target| target != project.as_str())
                {
                    return Err(outside().into());
                }
                fields.insert("project".into(), Value::String(project.to_string()));
            }
        }
        "read_thread" | "read_thread_item" | "open_thread" | "cancel_thread" | "update_thread" => {
            return check_reference(hub, project, name, args).await;
        }
        _ => {}
    }
    Ok(Access::Project(project))
}
