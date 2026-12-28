use crate::Tool;
use crate::forge::ForgeError;
use crate::server::Failure;
use crate::transcript::RenderError;
use artisan_api::{EngineId, Item, ItemId, ProjectId, Thread, ThreadId};
use forge_runs::Hub;
use forge_store::discovery;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub enum AwarenessError {
    #[error("read the arguments")]
    Arguments(#[source] serde_json::Error),
    #[error("read {field}")]
    Argument {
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
    #[error("scope must be project or host, not {scope}")]
    Scope { scope: String },
    #[error(
        "worker {target} not found or ambiguous ({found} matches); use the exact thread ID from list_agents"
    )]
    Worker { target: String, found: usize },
    #[error("item {item} not found")]
    ItemMissing { item: ItemId },
    #[error("item {item} belongs to thread {owner}, not {thread}")]
    ItemElsewhere {
        item: ItemId,
        owner: ThreadId,
        thread: String,
    },
    #[error("read item {item}")]
    Render {
        item: ItemId,
        #[source]
        source: RenderError,
    },
    #[error("offset {offset} must be a UTF-8 boundary from next_offset")]
    Offset { offset: u64 },
    #[error("read the cursor")]
    Cursor(#[source] serde_json::Error),
    #[error("unknown legacy state filter {state}")]
    LegacyState { state: String },
    #[error("provide 1..32 file paths, not {count}")]
    Paths { count: usize },
    #[error("normalize the path {path}")]
    Path { path: String },
}

impl AwarenessError {
    pub(crate) fn failure(&self) -> Failure {
        match self {
            Self::Forge { source, .. } => source.failure(),
            Self::Arguments(_)
            | Self::Argument { .. }
            | Self::Missing { .. }
            | Self::Scope { .. }
            | Self::Worker { .. }
            | Self::ItemMissing { .. }
            | Self::ItemElsewhere { .. }
            | Self::Render { .. }
            | Self::Offset { .. }
            | Self::Cursor(_)
            | Self::LegacyState { .. }
            | Self::Paths { .. } => Failure::Broken,
            Self::Path { .. } => Failure::Refused(self.to_string()),
        }
    }
}

fn forge<E: Into<ForgeError>>(step: &'static str) -> impl FnOnce(E) -> AwarenessError {
    move |source| AwarenessError::Forge {
        step,
        source: Box::new(source.into()),
    }
}

fn optional<T: serde::de::DeserializeOwned>(
    args: &Value,
    field: &'static str,
) -> Result<Option<T>, AwarenessError> {
    args.get(field).cloned().map_or(Ok(None), |value| {
        serde_json::from_value::<Option<T>>(value)
            .map_err(|source| AwarenessError::Argument { field, source })
    })
}

fn required(args: &Value, field: &'static str) -> Result<String, AwarenessError> {
    optional(args, field)?.ok_or(AwarenessError::Missing { field })
}

fn normalized(path: &str) -> Result<String, AwarenessError> {
    let invalid = || AwarenessError::Path {
        path: path.to_owned(),
    };
    let path = path.trim().replace('\\', "/");
    if path.len() > 4096 || path.chars().any(char::is_control) {
        return Err(invalid());
    }
    let drive = path.as_bytes().get(1..3) == Some(b":/");
    let network = path.starts_with("//");
    let prefix = if network {
        "//"
    } else if drive {
        ""
    } else if path.starts_with('/') {
        "/"
    } else {
        return Err(invalid());
    };
    let depth = if network { 2 } else { usize::from(drive) };
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() <= depth => return Err(invalid()),
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut normalized = format!("{prefix}{}", parts.join("/"));
    if drive && parts.len() == 1 {
        normalized.push('/');
    }
    Ok(if drive || network {
        normalized.to_lowercase()
    } else {
        normalized
    })
}

type Result<T, E = AwarenessError> = std::result::Result<T, E>;

fn object(required: &[&str], properties: Value) -> Value {
    let mut schema = json!({"type":"object","required":required});
    schema["properties"] = properties;
    schema
}

fn nullable(kind: &str) -> Value {
    json!({"type":[kind,"null"]})
}

fn project_schema() -> Value {
    object(
        &["id", "path", "name"],
        json!({"id":{"type":"string"},"path":{"type":"string"},"name":{"type":"string"}}),
    )
}

fn worker_properties() -> Value {
    json!({
        "agent":{"type":"string"},
        "thread":{"type":"string"},
        "title":nullable("string"),
        "parent_thread":nullable("string"),
        "harness":{"type":"string"},
        "model":nullable("string"),
        "execution_state":{"enum":["waiting_for_user","running","idle"]},
        "latest_run":{"oneOf":[object(&["id","thread_id","engine"], json!({"id":{"type":"string"},"thread_id":{"type":"string"},"engine":{"type":"string"}})),{"type":"null"}]},
        "last_activity_at":{"type":"integer"},
        "archived":{"type":"boolean"},
        "unread":{"type":"boolean"},
        "project":project_schema(),
        "follow_up":object(&["inspect","read"], json!({"inspect":{"type":"string"},"read":{"type":"string"}})),
    })
}

const WORKER_FIELDS: [&str; 13] = [
    "agent",
    "thread",
    "title",
    "parent_thread",
    "harness",
    "model",
    "execution_state",
    "latest_run",
    "last_activity_at",
    "archived",
    "unread",
    "project",
    "follow_up",
];

fn worker_schema() -> Value {
    object(&WORKER_FIELDS, worker_properties())
}

fn read_item_output() -> Value {
    object(
        &[
            "thread",
            "item",
            "offset",
            "text",
            "next_offset",
            "total_bytes",
        ],
        json!({"thread":{"type":"string"},"item":{"type":"string"},"offset":{"type":"integer","minimum":0},"text":{"type":"string"},"next_offset":nullable("integer"),"total_bytes":{"type":"integer","minimum":0}}),
    )
}

fn list_output() -> Value {
    object(
        &["observed_at", "scope", "workers", "next_cursor"],
        json!({
            "observed_at":{"type":"integer"},
            "scope":object(&["host","project","worktree","default","worktree_source"], json!({"host":{"const":"current_forge"},"project":nullable("string"),"worktree":nullable("string"),"default":{"type":"string"},"worktree_source":{"type":"string"}})),
            "workers":{"type":"array","items":worker_schema()},
            "next_cursor":nullable("string"),
        }),
    )
}

fn get_output() -> Value {
    object(
        &["observed_at", "worker"],
        json!({"observed_at":{"type":"integer"},"worker":worker_schema()}),
    )
}

fn files_output() -> Value {
    object(
        &["scope", "activity", "next_cursor", "coverage"],
        json!({
            "scope":object(&["project","host"], json!({"project":nullable("string"),"host":{"const":"current_forge"}})),
            "activity":{"type":"array","items":object(&["thread","title","item","operation","path","created_at","currently_running"], json!({"thread":{"type":"string"},"title":nullable("string"),"item":{"type":"string"},"operation":{"type":"string"},"path":{"type":"string"},"created_at":{"type":"integer"},"currently_running":{"type":"boolean"}}))},
            "next_cursor":nullable("string"),
            "coverage":{"type":"string"},
        }),
    )
}

fn harnesses_output() -> Value {
    object(
        &["harnesses"],
        json!({"harnesses":{"type":"array","items":object(&["harness","installation","sign_in","default_model","discovery","model_count"], json!({"harness":{"enum":harnesses()},"installation":object(&["state"], json!({"state":{"type":"string"}})),"sign_in":object(&["state"], json!({"state":{"type":"string"}})),"default_model":nullable("string"),"discovery":object(&["state"], json!({"state":{"type":"string"}})),"model_count":{"type":"integer","minimum":0}}))}}),
    )
}

fn models_output() -> Value {
    object(
        &["harness", "discovery", "models", "next_offset"],
        json!({"harness":{"enum":harnesses()},"discovery":object(&["state"], json!({"state":{"type":"string"}})),"models":{"type":"array","items":object(&["id","name"], json!({"id":{"type":"string"},"name":{"type":"string"}}))},"next_offset":nullable("integer")}),
    )
}

fn tool(
    name: &'static str,
    description: &'static str,
    properties: fn() -> Value,
    required: &'static [&'static str],
    output: fn() -> Value,
    read_only: bool,
) -> Tool {
    Tool {
        name,
        description,
        properties,
        required,
        output_schema: Some(output),
        read_only,
        destructive: false,
    }
}

fn list_properties() -> Value {
    json!({
        "scope":{"type":"string","enum":["project","host"],"description":"Default current project on this Forge. host includes all accessible projects; resolved scope is returned."},
        "project":{"type":"string","description":"Explicit project ID; otherwise caller's project."},
        "worktree":{"type":"string","description":"Exact absolute project path."},
        "parent":{"type":"string","description":"Only children of this thread. Omit to discover peer workers too."},
        "include_agents":{"type":"boolean","description":"Include spawned threads; default true for agents, false for threads."},
        "archived":{"type":"boolean","description":"Default false. Independent of execution status and unread state."},
        "unread":{"type":"boolean"},
        "title":{"type":"string","maxLength":256},
        "cursor":{"type":"string","description":"Opaque next_cursor from a previous page."},
        "limit":{"type":"integer","minimum":1,"maximum":200,"default":30}
    })
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "read_thread_item",
            "Read one long transcript item in bounded UTF-8 byte ranges. Use after a truncated read_thread result. Continue with next_offset until null; output can be included explicitly.",
            || json!({"item":{"type":"string"},"thread":{"type":"string"},"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":64000,"default":16000},"include_output":{"type":"boolean"}}),
            &["item"],
            read_item_output,
            true,
        ),
        tool(
            "list_active_agents",
            "List running workers and workers waiting for user input in the current project.",
            list_properties,
            &[],
            list_output,
            true,
        ),
        tool(
            "list_active_threads",
            "Find conversations with ongoing work in the current project. Set include_agents=true to include child conversations.",
            list_properties,
            &[],
            list_output,
            true,
        ),
        tool(
            "list_agents",
            "List current and historical workers across the current project, including top-level and child agents. Use list_active_agents for ongoing work; parent explicitly restricts discovery to one parent's children.",
            list_properties,
            &[],
            list_output,
            true,
        ),
        tool(
            "list_threads",
            "List conversations in the current project, newest activity first, with current worker state. Pagination applies after filters. Use scope=host for other projects and include_agents=true for child conversations.",
            list_properties,
            &[],
            list_output,
            true,
        ),
        tool(
            "get_agent",
            "Inspect one worker's execution state, project, and conversation history. Accepts the thread ID or spawned agent ID from discovery.",
            || json!({"agent":{"type":"string"}}),
            &["agent"],
            get_output,
            true,
        ),
        tool(
            "get_thread",
            "Inspect a conversation and its current worker. Use read_thread to retrieve messages and historical decisions.",
            || json!({"thread":{"type":"string"}}),
            &["thread"],
            get_output,
            true,
        ),
        tool(
            "find_threads_touching_files",
            "Find reported file activity and current work involving these paths. Use for unexpected changes, overlapping edits, or build failures from concurrent work. Historical touches are evidence, not ownership.",
            || json!({"paths":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":32},"project":{"type":"string"},"scope":{"type":"string","enum":["project","host"]},"limit":{"type":"integer","minimum":1,"maximum":200},"cursor":{"type":"string","description":"Opaque next_cursor from a previous page."},"match_mode":{"type":"string","enum":["exact","contains"],"default":"exact"}}),
            &["paths"],
            files_output,
            true,
        ),
        tool(
            "list_harnesses",
            "List harness installation, sign-in, default model, and discovery status without loading every model. Use list_models to find spawn_agent configuration choices.",
            || json!({}),
            &[],
            harnesses_output,
            true,
        ),
        tool(
            "list_models",
            "Find models and their supported configuration on one harness. Returns exact effort, variant, speed and context choices for spawn_agent. Defaults to a compact page; filter by query or model ID. Without a filter, lists the models the user's picker shows; set all=true to include the rest.",
            || json!({"harness":{"type":"string","enum":harnesses()},"query":{"type":"string"},"model":{"type":"string"},"all":{"type":"boolean","description":"Include models the user's picker hides. Default false."},"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":100}}),
            &["harness"],
            models_output,
            true,
        ),
    ]
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct List {
    scope: Option<String>,
    project: Option<String>,
    worktree: Option<String>,
    parent: Option<String>,
    include_agents: Option<bool>,
    archived: Option<bool>,
    unread: Option<bool>,
    title: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
    state: Option<String>,
}

fn project_scope(
    calling_project: &ProjectId,
    scope: Option<&str>,
    project: Option<String>,
) -> Result<Option<ProjectId>> {
    match (scope.unwrap_or("project"), project) {
        ("host", None) => Ok(None),
        ("project" | "host", Some(project)) => Ok(Some(ProjectId::from(project))),
        ("project", None) => Ok(Some(calling_project.clone())),
        (other, _) => Err(AwarenessError::Scope {
            scope: other.to_owned(),
        }),
    }
}

fn worker(hub: &Hub, worker: &discovery::Worker) -> Value {
    let state = match (worker.awaiting_user, hub.is_live(&worker.thread.id)) {
        (true, _) => "waiting_for_user",
        (_, true) => "running",
        _ => "idle",
    };
    json!({"agent":worker.thread.spawned_by.as_ref().map_or_else(||worker.thread.id.to_string(),ToString::to_string),"thread":worker.thread.id,"title":worker.thread.title,"parent_thread":worker.thread.parent_thread_id,"harness":worker.thread.config.engine,"model":worker.thread.config.model,"execution_state":state,"latest_run":worker.latest_run,"last_activity_at":worker.thread.activity_at,"archived":worker.thread.archived,"unread":worker.thread.is_unread(),"project":worker.project,"follow_up":{"inspect":"get_agent","read":"read_thread"}})
}

pub(crate) async fn resolve_agent(
    hub: &Hub,
    target: &str,
    project: Option<&ProjectId>,
) -> Result<ThreadId> {
    Ok(resolve_worker(hub, target, project).await?.thread.id)
}

async fn resolve_worker(
    hub: &Hub,
    target: &str,
    project: Option<&ProjectId>,
) -> Result<discovery::Worker> {
    let page = hub
        .store()
        .discover_workers(discovery::Query {
            target: Some(target.to_owned()),
            project: project.cloned(),
            include_agents: true,
            limit: 2,
            ..Default::default()
        })
        .await
        .map_err(forge("find the worker"))?;
    match <[_; 1]>::try_from(page.workers) {
        Ok([worker]) => Ok(worker),
        Err(workers) => Err(AwarenessError::Worker {
            target: target.to_owned(),
            found: workers.len(),
        }),
    }
}

pub(crate) async fn call(
    hub: &Hub,
    caller: &Thread,
    project: Option<&ProjectId>,
    raw_name: &str,
    arguments: &mut Value,
) -> Result<Option<Value>> {
    let name = artisan_api::canonical_tool_name(raw_name);
    match name {
        "read_thread_item" => {
            let id = ItemId::from(required(arguments, "item")?);
            let item = hub
                .store()
                .item(&id)
                .await
                .map_err(forge("load the item"))?
                .ok_or(AwarenessError::ItemMissing { item: id })?;
            read_item(hub, &item, arguments).await.map(Some)
        }
        "list_active_agents" | "list_active_threads" | "list_agents" | "list_threads" => {
            list_workers(hub, caller, name, raw_name, arguments.take()).await
        }
        "get_agent" | "get_thread" => get_worker(hub, project, name, arguments.take()).await,
        "list_harnesses" if raw_name != "harnesses" => {
            let engines = hub.engines();
            let harnesses = EngineId::ALL
                .into_iter()
                .map(|engine| {
                    let installation = engines.install_state(engine);
                    let listing = engines.cached_listing(engine);
                    let discovery = engines.discovery_state(engine);
                    json!({
                        "harness": engine,
                        "installation": installation,
                        "sign_in": engines.sign_in_state(engine),
                        "default_model": listing.default,
                        "discovery": discovery,
                        "model_count": listing.models.len(),
                    })
                })
                .collect();
            let mut result = json!({});
            result["harnesses"] = Value::Array(harnesses);
            Ok(Some(result))
        }
        "list_models" => list_models(hub, &caller.id, name, raw_name, arguments.take()).await,
        "find_threads_touching_files" => {
            find_files(hub, &caller.project_id, name, raw_name, arguments.take()).await
        }
        _ => Ok(None),
    }
}

pub(crate) async fn read_item(hub: &Hub, item: &Item, arguments: &Value) -> Result<Value> {
    if let Some(thread) = optional::<String>(arguments, "thread")?
        && thread != item.thread_id.as_str()
    {
        return Err(AwarenessError::ItemElsewhere {
            item: item.id.clone(),
            owner: item.thread_id.clone(),
            thread,
        });
    }
    let output = optional(arguments, "include_output")?.unwrap_or(false);
    let rendered = crate::transcript::render_item(hub.store(), item, output)
        .await
        .map_err(|source| AwarenessError::Render {
            item: item.id.clone(),
            source,
        })?;
    let offset = optional(arguments, "offset")?.unwrap_or(0);
    let limit = optional(arguments, "limit")?
        .unwrap_or(16000_u64)
        .clamp(1, 64000);
    let total = rendered.len();
    let slice = rendered
        .slice(offset, limit)
        .await
        .map_err(|error| match error {
            crate::transcript::SliceError::Offset { .. } => AwarenessError::Offset { offset },
            crate::transcript::SliceError::Render(source) => AwarenessError::Render {
                item: item.id.clone(),
                source,
            },
        })?;
    let mut result = json!({"thread": item.thread_id, "item": item.id, "offset": offset});
    result["text"] = Value::String(slice.text);
    result["next_offset"] = (slice.end < total).then_some(slice.end).into();
    result["total_bytes"] = total.into();
    Ok(result)
}

async fn list_workers(
    hub: &Hub,
    caller: &Thread,
    name: &str,
    raw_name: &str,
    arguments: Value,
) -> Result<Option<Value>> {
    let mut list: List = serde_json::from_value(arguments).map_err(AwarenessError::Arguments)?;
    if raw_name == "agent_list" {
        list.parent = Some(caller.id.to_string());
        list.scope = Some("host".to_owned());
    }
    if raw_name == "thread_list" && list.scope.is_none() {
        list.scope = Some("host".to_owned());
    }
    let project = project_scope(&caller.project_id, list.scope.as_deref(), list.project)?;
    let active = name.starts_with("list_active_") || list.state.as_deref() == Some("working");
    if let Some(state) = &list.state
        && !["working", "any", "archived", "unread"].contains(&state.as_str())
    {
        return Err(AwarenessError::LegacyState {
            state: state.clone(),
        });
    }
    let archived = list
        .archived
        .unwrap_or_else(|| list.state.as_deref() == Some("archived"));
    let unread = list
        .unread
        .or_else(|| (list.state.as_deref() == Some("unread")).then_some(true));
    let worktree = list.worktree.as_deref().map(normalized).transpose()?;
    let page = hub
        .store()
        .discover_workers(discovery::Query {
            project: project.clone(),
            parent: list.parent.map(ThreadId::from),
            include_agents: list
                .include_agents
                .unwrap_or_else(|| name.ends_with("agents")),
            active,
            live_threads: if active {
                hub.active_thread_ids()
            } else {
                Vec::new()
            },
            archived: Some(archived),
            unread,
            title: list.title.unwrap_or_default(),
            cursor: list
                .cursor
                .map(|s| serde_json::from_str(&s))
                .transpose()
                .map_err(AwarenessError::Cursor)?,
            worktree: worktree.clone(),
            limit: list.limit.unwrap_or(30),
            ..Default::default()
        })
        .await
        .map_err(forge("list the workers"))?;
    let mut result = json!({
        "observed_at": hub.store().now(),
        "scope": {
            "host": "current_forge",
            "project": project,
            "worktree": worktree,
            "default": "caller_project",
            "worktree_source": "project_path",
        },
    });
    result["workers"] = Value::Array(page.workers.into_iter().map(|w| worker(hub, &w)).collect());
    result["next_cursor"] = page.next_cursor.into();
    Ok(Some(result))
}

async fn get_worker(
    hub: &Hub,
    project: Option<&ProjectId>,
    name: &str,
    arguments: Value,
) -> Result<Option<Value>> {
    let key = match name {
        "get_agent" => "agent",
        _ => "thread",
    };
    let target = required(&arguments, key)?;
    let found = resolve_worker(hub, &target, project).await?;
    let mut result = json!({"observed_at": hub.store().now()});
    result["worker"] = worker(hub, &found);
    Ok(Some(result))
}

async fn list_models(
    hub: &Hub,
    _caller: &ThreadId,
    _name: &str,
    _raw_name: &str,
    arguments: Value,
) -> Result<Option<Value>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Models {
        harness: EngineId,
        query: Option<String>,
        model: Option<String>,
        #[serde(default)]
        all: bool,
        offset: Option<usize>,
        limit: Option<usize>,
    }
    let args: Models = serde_json::from_value(arguments).map_err(AwarenessError::Arguments)?;
    let listing = hub.engines().cached_listing(args.harness);
    let discovery = hub.engines().discovery_state(args.harness);
    let query = args.query.unwrap_or_default().to_lowercase();
    let offset = args.offset.unwrap_or(0);
    let limit = args.limit.unwrap_or(20).clamp(1, 100);
    let everything =
        args.all || args.model.is_some() || !query.is_empty() || !curates_models(hub).await?;
    let mut matches = artisan_api::visible_models(args.harness, &listing.models, everything)
        .into_iter()
        .map(|index| &listing.models[index])
        .filter(|model| {
            args.model.as_ref().is_none_or(|id| id == &model.id)
                && (query.is_empty()
                    || model.id.to_lowercase().contains(&query)
                    || model.name.to_lowercase().contains(&query))
        })
        .skip(offset);
    let page = matches.by_ref().take(limit).collect::<Vec<_>>();
    let next = matches.next().map(|_| offset.saturating_add(limit));
    Ok(Some(
        json!({"harness":args.harness,"discovery":discovery,"models":page,"next_offset":next}),
    ))
}

async fn curates_models(hub: &Hub) -> Result<bool> {
    let key = artisan_api::CURATED_MODELS_KEY;
    let stored = hub
        .store()
        .setting(key)
        .await
        .map_err(forge("read whether models are curated"))?;
    Ok(artisan_api::switch_decl(key).switch(stored.as_ref()).on())
}

async fn find_files(
    hub: &Hub,
    calling_project: &ProjectId,
    _name: &str,
    raw_name: &str,
    arguments: Value,
) -> Result<Option<Value>> {
    let mut args = arguments;
    let paths: Vec<String> = match optional::<String>(&args, "path")? {
        Some(path) => vec![path],
        None => serde_json::from_value(
            args.get_mut("paths")
                .ok_or(AwarenessError::Missing { field: "paths" })?
                .take(),
        )
        .map_err(AwarenessError::Arguments)?,
    };
    if paths.is_empty() || paths.len() > 32 {
        return Err(AwarenessError::Paths { count: paths.len() });
    }
    let project = project_scope(
        calling_project,
        optional::<String>(&args, "scope")?.as_deref(),
        optional(&args, "project")?,
    )?;
    let contains = optional::<String>(&args, "match_mode")?
        .as_deref()
        .unwrap_or(match raw_name {
            "threads_touching" => "contains",
            _ => "exact",
        })
        == "contains";
    let limit = optional(&args, "limit")?.unwrap_or(30_u64).clamp(1, 200) as u32;
    let paths = paths
        .into_iter()
        .map(|path| {
            if contains {
                Ok(path)
            } else {
                normalized(&path)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let page = hub
        .store()
        .discover_file_activity(
            project.clone(),
            paths,
            contains,
            optional::<String>(&args, "cursor")?
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(AwarenessError::Cursor)?,
            limit,
        )
        .await
        .map_err(forge("list the file activity"))?;
    let activity=page.activity.into_iter().map(|touch|json!({"thread":touch.thread,"title":touch.title,"item":touch.item,"operation":touch.operation,"path":touch.path,"created_at":touch.created_at,"currently_running":hub.is_live(&touch.thread)})).collect::<Vec<_>>();
    let mut result = json!({"scope": {"project": project, "host": "current_forge"}});
    result["activity"] = Value::Array(activity);
    result["next_cursor"] = page.next_cursor.into();
    result["coverage"] = "indexed tool-reported paths; historical activity is not ownership".into();
    Ok(Some(result))
}

#[cfg(test)]
#[path = "../tests/mcp/awareness.rs"]
mod tests;

fn harnesses() -> Vec<&'static str> {
    EngineId::ALL.iter().map(|engine| engine.as_str()).collect()
}
