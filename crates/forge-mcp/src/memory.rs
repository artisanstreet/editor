use crate::server::Tool;
use crate::tools::{CallToolError, forge};
use artisan_api::{ProjectId, ThreadId};
use forge_runs::{Hub, Refused};
use forge_store::memories::{
    InvalidMemory, Memory, MemoryEntry, MemoryKind, MemoryName, MemoryOrigin, MemoryScope,
    NewMemory, RememberFailure, Remembered, Revision,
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
                    "name": { "type": "string", "minLength": 1, "maxLength": 80, "pattern":"^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$", "description": "Use lowercase letters, digits and internal hyphens. Replace dots in versions with hyphens and keep the exact version in the body." },
                    "kind": { "type": "string", "enum": ["user", "feedback", "project", "reference"] },
                    "description": { "type": "string", "maxLength": 200, "description": "Write a short index line. Put the details in body." },
                    "inferred": { "type": "boolean", "description": "True for an inference. Leave false for a fact the user stated." },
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
            name: "search_memories",
            description: "Find relevant current memories by topic in this project and global preferences. Returns the most relevant matches with sources. Use memory_history for superseded facts.",
            properties: || json!({ "query": { "type": "string", "minLength": 1, "maxLength": 512 } }),
            required: &["query"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "memory_history",
            description: "Inspect the current and previous versions of a memory, newest first, with their sources. Correct a fact using remember with the same name and scope. Forget deletes its entire history.",
            properties: || json!({ "name": { "type": "string" }, "scope": scope_schema() }),
            required: &["name"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "recall",
            description: "Call once without names when a new task starts to get the index, global memories first and then this project's. Reuse that index until it changes. Pass names to read the full entries.",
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
        "search_memories" => search(hub, caller, arguments.take()).await?,
        "memory_history" => history(hub, caller, arguments.take()).await?,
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
        inferred: bool,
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
    .map_err(|error| {
        if let InvalidMemory::Name { name } = &error
            && name.contains('.')
            && let Ok(slug) = MemoryName::parse(&name.replace('.', "-"))
        {
            return Refused(format!(
                "{error}. Check recall before saving as {slug}. Keep the original version in body."
            ))
            .into();
        }
        refuse(error)
    })?;
    let name = memory.entry().name.clone();
    let origin = if asked.inferred {
        MemoryOrigin::Inferred {
            thread: caller.clone(),
        }
    } else {
        MemoryOrigin::Stated {
            thread: caller.clone(),
        }
    };
    match hub.store().remember_from(memory, origin).await {
        Ok(Remembered::Saved) => Ok(format!("Remembered {name}.")),
        Ok(Remembered::Replaced) => Ok(format!("Replaced {name}.")),
        Err(error) => match *error.cause {
            RememberFailure::Full { .. } => Err(refuse(&error.cause)),
            RememberFailure::Storage(_) | RememberFailure::Invalidate(_) => {
                Err(forge("save the memory")(error))
            }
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
    let names = asked
        .names
        .iter()
        .map(|name| MemoryName::parse(name))
        .collect::<Result<Vec<_>, _>>()
        .map_err(refuse)?;
    let groups = hub
        .store()
        .read_memories(&project, &names)
        .await
        .map_err(forge("read the memory"))?;
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for (name, memories) in names.into_iter().zip(groups) {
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

fn render_revisions(revisions: &[Revision], history: bool) -> String {
    if revisions.is_empty() {
        return "No matching memories.".to_owned();
    }
    let mut text = String::new();
    for (position, revision) in revisions.iter().enumerate() {
        let current = if history && position > 0 {
            "superseded"
        } else {
            "current"
        };
        let source = match &revision.origin {
            MemoryOrigin::Existing => "source unknown".to_owned(),
            MemoryOrigin::Stated { thread } => format!("stated in thread {thread}"),
            MemoryOrigin::Inferred { thread } => format!("inferred in thread {thread}"),
        };
        writeln!(
            text,
            "{current} · {source} · {} ms UTC",
            revision.memory.updated_at
        )
        .expect(STRING_WRITE);
        text.push_str(&render_memories(
            std::slice::from_ref(&revision.memory),
            &[],
        ));
    }
    text
}

async fn search(hub: &Hub, caller: &ThreadId, arguments: Value) -> Result<String> {
    #[derive(Deserialize)]
    struct Search {
        query: String,
    }
    let asked: Search = args(arguments)?;
    if asked.query.trim().is_empty() || asked.query.chars().count() > 512 {
        return Err(refuse("Search using 1 to 512 characters"));
    }
    let project = project_of(hub, caller).await?;
    let found = hub
        .store()
        .search_memories(&project, &asked.query, 8)
        .await
        .map_err(forge("search current memories"))?;
    Ok(render_revisions(&found, false))
}

async fn history(hub: &Hub, caller: &ThreadId, arguments: Value) -> Result<String> {
    #[derive(Deserialize)]
    struct History {
        name: String,
        #[serde(default)]
        scope: Reach,
    }
    let asked: History = args(arguments)?;
    let name = MemoryName::parse(&asked.name).map_err(refuse)?;
    let scope = scope_of(hub, caller, asked.scope).await?;
    let found = hub
        .store()
        .memory_history(&scope, &name)
        .await
        .map_err(forge("read corrections"))?;
    Ok(render_revisions(&found, true))
}
