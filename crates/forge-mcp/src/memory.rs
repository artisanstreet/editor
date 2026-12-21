use crate::server::Tool;
use crate::tools::{CallToolError, forge};
use artisan_api::{ProjectId, ThreadId};
use forge_runs::{Hub, Refused};
use forge_store::memories::{
    Memory, MemoryEntry, MemoryKind, MemoryName, MemoryScope, NewMemory, RememberFailure,
    Remembered,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write as _;

type Result<T, E = CallToolError> = std::result::Result<T, E>;

const MAX_RECALLED: usize = 20;
const STRING_WRITE: &str = "invariant: writing to a String cannot fail";

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Reach {
    #[default]
    Project,
    Global,
}

fn scope_schema() -> Value {
    json!({
        "type": "string",
        "enum": ["project", "global"],
        "default": "project",
        "description": "project: only threads in this project see it. global: every thread in every project sees it; use for facts about the user and how they want agents to work.",
    })
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "remember",
            description: "Save one fact to Artisan memory, shared by every harness. Saving a name that already exists in that scope replaces it. Kinds: user (who the user is), feedback (how they want you to work, with why), project (goals and constraints the code doesn't show), reference (pointers to external resources).",
            properties: || {
                json!({
                    "name": { "type": "string", "description": "Short kebab-case slug, unique within the scope" },
                    "kind": { "type": "string", "enum": ["user", "feedback", "project", "reference"] },
                    "description": { "type": "string", "maxLength": 200, "description": "One line used to decide relevance from the index" },
                    "body": { "type": "string", "description": "The fact. For feedback and project, follow it with Why: and How to apply: lines" },
                    "scope": scope_schema(),
                })
            },
            required: &["name", "kind", "description", "body"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "forget",
            description: "Delete a memory that turned out to be wrong or no longer applies.",
            properties: || json!({ "name": { "type": "string" }, "scope": scope_schema() }),
            required: &["name"],
            output_schema: None,
            read_only: false,
            destructive: true,
        },
        Tool {
            name: "recall",
            description: "Without names: the index of memories this thread sees (global ones, then this project's), one line each. With names: their full text. Call it without names at the start of a task.",
            properties: || {
                json!({
                    "names": { "type": "array", "items": { "type": "string" }, "maxItems": MAX_RECALLED },
                })
            },
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
    ]
}

pub(crate) async fn call(
    hub: &Hub,
    caller: &ThreadId,
    name: &str,
    arguments: &mut Value,
) -> Result<Option<String>> {
    let text = match name {
        "remember" => remember(hub, caller, arguments.take()).await?,
        "forget" => forget(hub, caller, arguments.take()).await?,
        "recall" => recall(hub, caller, arguments.take()).await?,
        _ => return Ok(None),
    };
    Ok(Some(text))
}

fn args<T: serde::de::DeserializeOwned>(arguments: Value) -> Result<T> {
    serde_json::from_value(arguments)
        .map_err(|error| Refused(format!("Those arguments don't fit: {error}")).into())
}

fn refuse(error: impl std::fmt::Display) -> CallToolError {
    Refused(format!("{error}.")).into()
}

async fn project_of(hub: &Hub, caller: &ThreadId) -> Result<ProjectId> {
    hub.store()
        .thread(caller)
        .await
        .map_err(forge("read the caller's thread"))?
        .map(|thread| thread.project_id)
        .ok_or_else(|| CallToolError::Vanished {
            thread: caller.clone(),
        })
}

async fn scope_of(hub: &Hub, caller: &ThreadId, reach: Reach) -> Result<MemoryScope> {
    Ok(match reach {
        Reach::Global => MemoryScope::Global,
        Reach::Project => MemoryScope::Project(project_of(hub, caller).await?),
    })
}

async fn remember(hub: &Hub, caller: &ThreadId, arguments: Value) -> Result<String> {
    #[derive(Deserialize)]
    struct Remember {
        name: String,
        kind: MemoryKind,
        description: String,
        body: String,
        #[serde(default)]
        scope: Reach,
    }
    let asked: Remember = args(arguments)?;
    let scope = scope_of(hub, caller, asked.scope).await?;
    let memory = NewMemory::new(
        scope,
        &asked.name,
        asked.kind,
        &asked.description,
        &asked.body,
    )
    .map_err(refuse)?;
    let name = memory.entry().name.clone();
    match hub.store().remember(memory).await {
        Ok(Remembered::Saved) => Ok(format!("Remembered {name}.")),
        Ok(Remembered::Replaced) => Ok(format!("Replaced {name}.")),
        Err(error) => match *error.cause {
            RememberFailure::Full { .. } => Err(refuse(&error.cause)),
            RememberFailure::Storage(_) => Err(forge("save the memory")(error)),
        },
    }
}

async fn forget(hub: &Hub, caller: &ThreadId, arguments: Value) -> Result<String> {
    #[derive(Deserialize)]
    struct Forget {
        name: String,
        #[serde(default)]
        scope: Reach,
    }
    let asked: Forget = args(arguments)?;
    let name = MemoryName::parse(&asked.name).map_err(refuse)?;
    let scope = scope_of(hub, caller, asked.scope).await?;
    let forgotten = hub
        .store()
        .forget(&scope, &name)
        .await
        .map_err(forge("forget the memory"))?;
    Ok(if forgotten {
        format!("Forgot {name}.")
    } else {
        format!("There is no memory {name} in that scope.")
    })
}

async fn recall(hub: &Hub, caller: &ThreadId, arguments: Value) -> Result<String> {
    #[derive(Deserialize)]
    struct Recall {
        #[serde(default)]
        names: Vec<String>,
    }
    let asked: Recall = args(arguments)?;
    let project = project_of(hub, caller).await?;
    if asked.names.is_empty() {
        let index = hub
            .store()
            .memory_index(&project)
            .await
            .map_err(forge("list the memories"))?;
        return Ok(render_index(&index));
    }
    if asked.names.len() > MAX_RECALLED {
        return Err(refuse(format_args!(
            "Recall at most {MAX_RECALLED} memories at once"
        )));
    }
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for asked_name in &asked.names {
        let name = MemoryName::parse(asked_name).map_err(refuse)?;
        let memories = hub
            .store()
            .read_memory(&project, &name)
            .await
            .map_err(forge("read the memory"))?;
        if memories.is_empty() {
            missing.push(name);
        }
        found.extend(memories);
    }
    Ok(render_memories(&found, &missing))
}

fn scope_label(scope: &MemoryScope) -> &'static str {
    match scope {
        MemoryScope::Global => "global",
        MemoryScope::Project(_) => "project",
    }
}

fn render_index(entries: &[MemoryEntry]) -> String {
    if entries.is_empty() {
        return "No memories yet.".to_owned();
    }
    let mut out = String::new();
    for entry in entries {
        writeln!(
            out,
            "- {} ({}, {}): {}",
            entry.name,
            scope_label(&entry.scope),
            entry.kind.as_str(),
            entry.description
        )
        .expect(STRING_WRITE);
    }
    out
}

fn render_memories(found: &[Memory], missing: &[MemoryName]) -> String {
    let mut out = String::new();
    for memory in found {
        let entry = &memory.entry;
        writeln!(
            out,
            "## {} ({}, {})\n{}\n\n{}\n",
            entry.name,
            scope_label(&entry.scope),
            entry.kind.as_str(),
            entry.description,
            memory.body
        )
        .expect(STRING_WRITE);
    }
    if !missing.is_empty() {
        let names: Vec<_> = missing.iter().map(MemoryName::as_str).collect();
        writeln!(out, "No memory named {}.", names.join(", ")).expect(STRING_WRITE);
    }
    out
}
