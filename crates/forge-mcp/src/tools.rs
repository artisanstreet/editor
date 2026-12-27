use crate::forge::ForgeError;
use crate::format;
use crate::server::{Failure, Tool};
use crate::servers;
use crate::transcript::{self, Options, RenderError};
use artisan_api::{
    EditorCall, EditorReply, EngineId, InstallState, ItemId, ItemsQuery, McpMutation, McpServer,
    Permissions, ProjectId, SettingOwner, SignInState, ThreadId, UpdateThread, setting_decl,
};
use forge_runs::{ConfigChange, Hub, Refused, SpawnAgent, ThreadMessage};
use forge_store::{GrepCursor, GrepQuery, RecallKind, RecallScope, SearchCursor};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum CallToolError {
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error("{step}")]
    Forge {
        step: &'static str,
        #[source]
        source: Box<ForgeError>,
    },
    #[error("thread {thread} disappeared while it was changed")]
    Vanished { thread: ThreadId },
    #[error("render the thread")]
    Render(#[source] RenderError),
    #[error("list the models of {engine}")]
    Models {
        engine: EngineId,
        #[source]
        source: serde_json::Error,
    },
    #[error("read the saved MCP servers")]
    McpServers(#[source] serde_json::Error),
    #[error("read the Editor's answer to {call}")]
    EditorReply {
        call: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error(transparent)]
    Machines(#[from] crate::machines::MachinesError),
    #[error(transparent)]
    Attach(#[from] crate::images::AttachError),
}

impl CallToolError {
    pub(crate) fn failure(&self) -> Failure {
        match self {
            Self::Refused(refused) => Failure::Refused(refused.to_string()),
            Self::Machines(error) => Failure::Refused(diagnostics::chain(error)),
            Self::Attach(error) => error.failure(),
            Self::Forge { source, .. } => source.failure(),
            Self::Vanished { .. }
            | Self::Render(_)
            | Self::Models { .. }
            | Self::McpServers(_)
            | Self::EditorReply { .. } => Failure::Broken,
        }
    }
}

type Result<T, E = CallToolError> = std::result::Result<T, E>;

const STRING_WRITE: &str = "invariant: writing to a String cannot fail";

fn editor_reply<T: DeserializeOwned>(call: &'static str, reply: Value) -> Result<T> {
    serde_json::from_value(reply).map_err(|source| CallToolError::EditorReply { call, source })
}

#[derive(Deserialize)]
pub(crate) struct EditorHost {
    pub(crate) id: String,
    pub(crate) name: String,
    address: String,
    connected: bool,
    pub(crate) is_caller: bool,
}

pub(crate) async fn editor_hosts(hub: &Hub) -> Result<Vec<EditorHost>> {
    let hosts = hub
        .call_editor(EditorCall::HostsList)
        .await
        .map_err(forge("list the hosts in the Editor"))?;
    editor_reply("list_hosts", hosts)
}

#[derive(Deserialize)]
struct SignInStarted {
    authorize_url: String,
}

pub(crate) fn forge<E: Into<ForgeError>>(step: &'static str) -> impl FnOnce(E) -> CallToolError {
    move |source| CallToolError::Forge {
        step,
        source: Box::new(source.into()),
    }
}

const OWN_SERVERS: [&str; 3] = ["artisan", "computer", "artisan_browser"];

const HARNESS: &str = "claude, codex, opencode or antigravity";

fn scope_properties() -> Value {
    json!({
        "thread": { "type": "string", "description": "Only this thread." },
        "project": { "type": "string", "description": "Only this project's threads (an id from list_projects)." },
        "harness": { "type": "string", "description": format!("Only threads on this harness: {HARNESS}.") },
        "kinds": { "type": "array", "items": { "type": "string", "enum": ["user", "assistant", "tool", "agent", "plan", "question", "notice", "error", "image", "compaction"] }, "description": "Only these item kinds." },
        "since_days": { "type": "number", "description": "Only items from the last this many days." },
        "skip_archived": { "type": "boolean", "description": "Leave archived threads out (default false)." },
    })
}

fn with_scope(mut properties: Value) -> Value {
    if let (Some(properties), Value::Object(scope)) =
        (properties.as_object_mut(), scope_properties())
    {
        properties.extend(scope);
    }
    properties
}

fn read_properties() -> Value {
    json!({
        "thread": { "type": "string", "description": "The thread's id or artisan:// link (artisan://thread/<machine>/<thread> reads it on that machine); this one when left out." },
        "item": { "type": "string", "description": "Read around this item (from a search or grep hit)." },
        "before": { "type": "integer", "description": "With item: how many items before it (default 5)." },
        "after": { "type": "integer", "description": "With item: how many items after it (default 5)." },
        "cursor": { "type": "integer", "description": "Without item: read items older than this (`older` from a previous page)." },
        "limit": { "type": "integer", "description": "Without item: how many of the newest items (default 20, at most 100)." },
        "whole": { "type": "boolean", "description": "Don't cut long texts (use with item and before=0, after=0 for one whole item)." },
        "include_output": { "type": "boolean", "description": "Show tool output (failed commands always show theirs)." },
    })
}

pub(crate) fn tools() -> Vec<Tool> {
    [
        recall_tools(),
        thread_tools(),
        agent_tools(),
        setting_tools(),
        host_tools(),
        project_tools(),
        extension_tools(),
        navigation_tools(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn recall_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "search_threads",
            description: "Ranked full-text search over every thread's messages, plans, commands, errors and file paths. Use it when the user refers to another thread or to earlier work (\"like we did in the thread where...\"). Each hit names its thread and item; read around it with read_thread. Words of three letters or more match anywhere in a word.",
            properties: || {
                with_scope(json!({
                    "query": { "type": "string", "description": "Words to find; an exact phrase ranks first." },
                    "include_output": { "type": "boolean", "description": "Also search tool output (slower; default false)." },
                    "limit": { "type": "integer", "description": "Hits per page (default 15, at most 100)." },
                    "cursor": { "type": "string", "description": "The cursor a previous page said continues." },
                }))
            },
            required: &["query"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "grep_threads",
            description: "Regex search, line by line, over every thread's messages, plans, commands and errors, newest first, like rg. Returns each matching line with its thread, item and context; when older items remain, it says which cursor continues.",
            properties: || {
                with_scope(json!({
                    "pattern": { "type": "string", "description": "A Rust regex." },
                    "ignore_case": { "type": "boolean" },
                    "include_output": { "type": "boolean", "description": "Also read tool output." },
                    "context": { "type": "integer", "description": "Lines around each match (at most 10)." },
                    "max_matches": { "type": "integer", "description": "Default 50, at most 500." },
                    "cursor": { "type": "string", "description": "The cursor a previous page said continues." },
                }))
            },
            required: &["pattern"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "read_thread",
            description: "Reads a thread's items: the newest page, older pages by cursor, or the items around one item. Long texts are cut unless whole=true.",
            properties: read_properties,
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "find_threads_touching_files",
            description: "The threads that read, created, edited or deleted a file whose path contains `path`, newest first.",
            properties: || {
                json!({
                    "path": { "type": "string", "description": "A path or part of one, such as scene.rs or crates/editor-aqua/." },
                    "project": { "type": "string" },
                    "limit": { "type": "integer", "description": "Default 30." },
                })
            },
            required: &["path"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "list_threads",
            description: "Threads, newest activity first, with their harness, model and state. Agent threads are listed only with parent.",
            properties: || {
                json!({
                    "project": { "type": "string" },
                    "state": { "type": "string", "enum": ["any", "working", "unread", "archived"], "description": "Default any (not archived)." },
                    "title": { "type": "string", "description": "Only threads whose title or project contains this." },
                    "parent": { "type": "string", "description": "Only the agents this thread started." },
                    "limit": { "type": "integer", "description": "Default 30, at most 200." },
                })
            },
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
    ]
}

fn thread_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "create_thread",
            description: "Starts a new top-level thread the user will see in the sidebar, and sends it the prompt. `host` names the machine it runs on (list_hosts). Engine, model, effort, speed, variant, context window, engine options and permissions default to this thread's; anything changed or filled in comes back as a warning. On another machine the thread takes this thread's settings as they are, its project defaults to the one with this project's name there, and you get back an artisan://thread/<machine>/<thread> link for read_thread. For work you need back, use spawn_agent instead.",
            properties: || {
                json!({
                    "host": { "type": "string", "description": "The machine to run it on: `here` for this thread's machine, or a name or id from list_hosts." },
                    "title": { "type": "string" },
                    "prompt": { "type": "string", "description": "Its first message; empty starts it idle." },
                    "project": { "type": "string", "description": "Default this thread's project." },
                    "harness": { "type": "string", "description": HARNESS },
                    "model": { "type": "string" },
                    "effort": { "type": "string", "description": "An effort id from list_models. For OpenCode reasoning choices use variant." },
                    "speed": { "type": "string", "description": "A speed id from list_models." },
                    "variant": { "type": "string", "description": "A variant id from list_models (including OpenCode reasoning choices)." },
                    "context_window": { "type": "integer", "minimum": 1, "maximum": 100_000_000, "description": "A context_windows override_tokens value from list_models. Use options.context_window=null to restore the standard window." },
                    "options": { "type": "object", "additionalProperties": true, "description": "Engine-specific options, merged over inherited options for the same harness and model. context_window takes precedence over options.context_window." },
                    "permissions": { "type": "string", "enum": ["auto", "full"] },
                    "images": images_schema(),
                })
            },
            required: &["host", "title"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "cancel_thread",
            description: "Stops another thread's running turn, and the agents it started.",
            properties: || json!({ "thread": { "type": "string" } }),
            required: &["thread"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "message_thread",
            description: "Sends a message to an existing thread, as this thread. Asks the user first, every time. A working thread takes it while it works; an idle one starts a turn. It cannot answer a question or approval waiting on the user. For agents you spawned use message_agent.",
            properties: || {
                json!({
                    "thread": { "type": "string", "description": "The thread's id or artisan:// link. A thread on another machine takes text only." },
                    "text": { "type": "string" },
                    "images": images_schema(),
                    "interrupt": { "type": "boolean", "description": "Claude threads only: stop what the thread is doing and hand it the message now. Default false, which waits for its next step." },
                })
            },
            required: &["thread", "text"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "update_thread",
            description: "Renames, archives or unarchives a thread, settles it (marks it seen), marks it unread, or changes its harness, model and other run settings for its next turn. Left-out settings stay; a value that doesn't fit comes back as a warning. Permissions never exceed this thread's. The thread defaults to this one.",
            properties: || {
                json!({
                    "thread": { "type": "string" },
                    "title": { "type": "string" },
                    "archived": { "type": "boolean" },
                    "settled": { "type": "boolean", "description": "true marks it read and settled." },
                    "unread": { "type": "boolean", "description": "true marks it unread." },
                    "harness": { "type": "string", "description": HARNESS },
                    "model": { "type": "string" },
                    "effort": { "type": "string", "description": "An effort id from list_models. For OpenCode reasoning choices use variant." },
                    "speed": { "type": "string", "description": "A speed id from list_models." },
                    "variant": { "type": "string", "description": "A variant id from list_models (including OpenCode reasoning choices)." },
                    "context_window": { "type": "integer", "minimum": 1, "maximum": 100_000_000, "description": "A context_windows override_tokens value from list_models. Use options.context_window=null to restore the standard window." },
                    "options": { "type": "object", "additionalProperties": true, "description": "Engine-specific options, merged over the thread's options when harness and model stay the same." },
                    "permissions": { "type": "string", "enum": ["auto", "full"] },
                })
            },
            required: &[],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "list_requests",
            description: "Approvals and questions waiting on the user, across threads. Only the user answers them. Questions from agents go to the thread that started them instead.",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
    ]
}

fn agent_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "list_harnesses",
            description: "Each harness with whether it is installed and signed in, its default model, and its complete model catalog: efforts and notes, speeds, variants, defaults, exact context windows and override values, image support, descriptions, labs and gateways. OpenCode reasoning choices are variants, not efforts. Pick spawn_agent's harness and model from here.",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "spawn_agent",
            description: "Starts a child agent on any harness and model, working on `prompt` alone: nothing of this conversation goes along, so the prompt is the whole brief. Left-out settings come from this thread; when the harness differs or a value doesn't fit, a default is used and named in `warnings`. Returns at once with the agent's id. Then wait_for_agents for its result, or set background=true and the result arrives as a message when it finishes. Permissions never exceed this thread's. The user sees the agent with its harness in the Agents panel. `host` names the machine it runs on (list_hosts); on another machine the agent takes this thread's settings as they are, works in the project with this project's name there, and message_agent, answer_agent, read_agent, cancel_agent and wait_for_agents reach it the same way.",
            properties: || {
                json!({
                    "host": { "type": "string", "description": "The machine to run it on: `here` for this thread's machine, or a name or id from list_hosts." },
                    "task": { "type": "string", "description": "A few words naming the work; the agent's label." },
                    "prompt": { "type": "string" },
                    "harness": { "type": "string", "description": HARNESS },
                    "model": { "type": "string" },
                    "effort": { "type": "string", "description": "An effort id from list_models. For OpenCode reasoning choices use variant." },
                    "speed": { "type": "string", "description": "A speed id from list_models." },
                    "variant": { "type": "string", "description": "A variant id from list_models (including OpenCode reasoning choices)." },
                    "context_window": { "type": "integer", "minimum": 1, "maximum": 100_000_000, "description": "A context_windows override_tokens value from list_models. Use options.context_window=null to restore the standard window." },
                    "options": { "type": "object", "additionalProperties": true, "description": "Engine-specific options, merged over inherited options for the same harness and model. context_window takes precedence over options.context_window." },
                    "permissions": { "type": "string", "enum": ["auto", "full"] },
                    "background": { "type": "boolean" },
                    "images": images_schema(),
                    "project": { "type": "string", "description": "On another machine, the project there; default this project's name." },
                })
            },
            required: &["host", "task", "prompt"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "wait_for_agents",
            description: "Waits until the agents settle or ask something (with any=true: until one does), up to timeout_seconds (default 300, at most 540), and returns each one's state, its open questions and, once done, its last reply. Answer a question with answer_agent, then call again to keep waiting.",
            properties: || {
                json!({
                    "agents": { "type": "array", "items": { "type": "string" } },
                    "any": { "type": "boolean" },
                    "timeout_seconds": { "type": "integer" },
                })
            },
            required: &["agents"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "message_agent",
            description: "Send a follow-up to a child agent you spawned, using its agent ID.",
            properties: || json!({ "agent": { "type": "string" }, "text": { "type": "string" }, "images": images_schema() }),
            required: &["agent", "text"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "answer_agent",
            description: "Answers a question one of your agents asked. The question and its id come in a message or from wait_for_agents. Answer from what you know; when only the user can decide, ask the user in this thread first and pass the answer on.",
            properties: || {
                json!({
                    "agent": { "type": "string" },
                    "question": { "type": "string", "description": "The question's id." },
                    "answers": {
                        "type": "array",
                        "description": "One answer per part, in order: an option's label or your own words, a list of labels where several can be chosen, or null to skip.",
                        "items": { "anyOf": [
                            { "type": "string" },
                            { "type": "array", "items": { "type": "string" } },
                            { "type": "null" }
                        ] }
                    },
                })
            },
            required: &["agent", "question", "answers"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "read_agent",
            description: "Read a discovered peer or child worker's conversation, using its thread or agent ID. read_thread_item continues long items.",
            properties: || {
                let mut properties = read_properties();
                if let Some(properties) = properties.as_object_mut() {
                    properties.remove("thread");
                    properties.insert("agent".into(), json!({ "type": "string" }));
                }
                properties
            },
            required: &["agent"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "cancel_agent",
            description: "Stops one of this thread's spawned agents and every agent it started.",
            properties: || json!({ "agent": { "type": "string" } }),
            required: &["agent"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "list_agents",
            description: "Workers across the current project; use parent to restrict discovery to one parent.",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
    ]
}

fn setting_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "list_settings",
            description: "Every setting with its value, description and allowed values. Settings belong to the account and are the same on every computer.",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "get_setting",
            description: "One setting's value.",
            properties: || json!({ "key": { "type": "string" } }),
            required: &["key"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "set_setting",
            description: "Changes a setting. The value must fit its declaration (list_settings).",
            properties: || json!({ "key": { "type": "string" }, "value": {}, "navigate_user": navigate_user_schema() }),
            required: &["key", "value"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
    ]
}

fn host_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "list_hosts",
            description: "The machines on this Forge's Artisan account that threads can run on, with this thread's machine marked. Without an account, the Forges this Editor is paired with (needs the Editor open).",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "remove_host",
            description: "Removes a computer from the Editor's list (by id or name). Asks the user first. Computers join by signing in to the account, so there is no tool to add one.",
            properties: || json!({ "host": { "type": "string" } }),
            required: &["host"],
            output_schema: None,
            read_only: false,
            destructive: true,
        },
        Tool {
            name: "switch_host",
            description: "Moves the Editor to another host (by id or name).",
            properties: || json!({ "host": { "type": "string" } }),
            required: &["host"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
    ]
}

fn project_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "list_projects",
            description: "The projects on this host: id, name and folder.",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "add_project",
            description: "Adds a folder on this host as a project. Asks the user first.",
            properties: || json!({ "path": { "type": "string" }, "name": { "type": "string" } }),
            required: &["path"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "remove_project",
            description: "Removes a project from Artisan (the folder stays). Asks the user first.",
            properties: || json!({ "project": { "type": "string" } }),
            required: &["project"],
            output_schema: None,
            read_only: false,
            destructive: true,
        },
    ]
}

#[expect(
    clippy::too_many_lines,
    reason = "one schema per tool, in the order the docs list them"
)]
fn extension_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "list_mcp_servers",
            description: "The MCP servers every harness gets, with whether each is on and signed in. Environment and header values stay hidden.",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "add_mcp_server",
            description: "Adds or replaces an MCP server for every harness: a command (with args and env) or a url (with headers and sse). Replacing the same url keeps its headers and sse unless given. Asks the user first. New threads get it.",
            properties: || {
                json!({
                    "name": { "type": "string" },
                    "command": { "type": "string" },
                    "args": { "type": "array", "items": { "type": "string" } },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "url": { "type": "string" },
                    "headers": { "type": "object", "additionalProperties": { "type": "string" }, "description": "HTTP headers sent to a url server, such as Authorization. Values are kept secret and never shown again; {} removes them." },
                    "sse": { "type": "boolean", "description": "The url speaks the older SSE transport (default false)." },
                    "enabled": { "type": "boolean", "description": "false saves it turned off. Default on for a new server, unchanged for an existing one." },
                    "navigate_user": navigate_user_schema(),
                })
            },
            required: &["name"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "remove_mcp_server",
            description: "Removes an MCP server from every harness. Asks the user first.",
            properties: || json!({ "name": { "type": "string" } }),
            required: &["name"],
            output_schema: None,
            read_only: false,
            destructive: true,
        },
        Tool {
            name: "set_mcp_server_enabled",
            description: "Turns a saved MCP server on or off in every harness without changing it. Asks the user first. New threads follow it.",
            properties: || json!({ "name": { "type": "string" }, "enabled": { "type": "boolean" } }),
            required: &["name", "enabled"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "sign_in_mcp_server",
            description: "Signs in to an HTTP MCP server that refuses without one (HTTP 401; list_mcp_servers says `needs sign-in`), with the OAuth flow MCP specifies. Returns the link the user approves in their browser; Artisan then keeps the token for every harness and new threads get the server's tools. Needs the Editor open. Don't open settings for this.",
            properties: || json!({ "name": { "type": "string" }, "navigate_user": navigate_user_schema() }),
            required: &["name"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "sign_out_mcp_server",
            description: "Signs out of an MCP server that list_mcp_servers shows as signed in: Artisan forgets its token and new threads lose its tools until someone signs in again. Asks the user first.",
            properties: || json!({ "name": { "type": "string" } }),
            required: &["name"],
            output_schema: None,
            read_only: false,
            destructive: true,
        },
        Tool {
            name: "list_skills",
            description: "The skills Artisan manages and which are on.",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "set_skill_enabled",
            description: "Turns a managed skill on or off in every harness.",
            properties: || json!({ "id": { "type": "string" }, "enabled": { "type": "boolean" } }),
            required: &["id", "enabled"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "install_skill",
            description: "Installs a skill folder (with a SKILL.md) for every harness: Artisan copies it into its own store and keeps it in each harness. Use this instead of writing into a harness's skills folder. Asks the user first; `replace` updates a skill of the same name.",
            properties: || {
                json!({
                    "path": { "type": "string", "description": "Absolute path of the skill folder" },
                    "replace": { "type": "boolean" },
                })
            },
            required: &["path"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "get_global_prompt",
            description: "The global prompt every harness reads.",
            properties: || json!({}),
            required: &[],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "set_global_prompt",
            description: "Replaces the global prompt every harness reads. Asks the user first.",
            properties: || json!({ "text": { "type": "string" }, "navigate_user": navigate_user_schema() }),
            required: &["text"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "set_harness_default_model",
            description: "The model new threads on a harness start with.",
            properties: || json!({ "harness": { "type": "string", "description": HARNESS }, "model": { "type": "string" }, "navigate_user": navigate_user_schema() }),
            required: &["harness", "model"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "install_harness",
            description: "Installs or updates a harness. Asks the user first; the install continues in the background (watch list_harnesses).",
            properties: || json!({ "harness": { "type": "string", "description": HARNESS }, "navigate_user": navigate_user_schema() }),
            required: &["harness"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
    ]
}

fn navigation_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "open_thread",
            description: "Opens a thread in the user's Editor.",
            properties: || json!({ "thread": { "type": "string" } }),
            required: &["thread"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "open_settings",
            description: "Opens a settings page in the user's Editor: general, hosts, about, threads, global-prompt, extensions, engines, or engines/<harness> for one harness.",
            properties: || json!({ "page": { "type": "string" } }),
            required: &["page"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
    ]
}

fn images_schema() -> Value {
    json!({
        "type": "array",
        "items": { "type": "string" },
        "description": "Absolute paths of image files on this machine to attach. Threads on another machine take none.",
    })
}

fn navigate_user_schema() -> Value {
    json!({
        "type": "boolean",
        "description": "Also take the user to the page this changes in their Editor. Only when the user asked to be taken there; default false.",
    })
}

async fn navigate_if_asked(hub: &Hub, navigate_user: bool, page: &str) -> String {
    if !navigate_user {
        return String::new();
    }
    match hub
        .call_editor(EditorCall::OpenSettings {
            page: page.to_owned(),
        })
        .await
    {
        Ok(_) => format!(" Opened settings: {page}."),
        Err(error) => format!(" Couldn't open settings: {error}"),
    }
}

async fn listed_editor_settings(
    hub: &Hub,
    mut keys: impl Iterator<Item = &'static str> + Clone,
) -> Result<Vec<Value>> {
    let mut values = Vec::new();
    let Some(first) = keys.next() else {
        return Ok(values);
    };
    let request = EditorCall::SettingGet {
        key: first.to_owned(),
        also: keys.clone().map(str::to_owned).collect(),
    };
    match hub.call_editor(request).await {
        Ok(batch @ Value::Array(_)) => {
            let replies: Vec<EditorReply> = editor_reply("list_settings", batch)?;
            for reply in replies {
                match reply {
                    EditorReply::Ok(value) => values.push(value),
                    EditorReply::Error(_) => break,
                }
            }
        }
        Ok(first_value) => {
            values.push(first_value);
            for key in keys {
                let request = EditorCall::SettingGet {
                    key: key.to_owned(),
                    also: Vec::new(),
                };
                match hub.call_editor(request).await {
                    Ok(value) => values.push(value),
                    Err(error) => {
                        tracing::debug!(%error, key, "Editor settings unavailable");
                        break;
                    }
                }
            }
        }
        Err(error) => tracing::debug!(%error, key = first, "Editor settings unavailable"),
    }
    Ok(values)
}

fn current_setting(key: &str) -> Result<&'static artisan_api::SettingDecl> {
    if let Some(replacement) = artisan_api::superseded_setting(key) {
        return Err(Refused(format!(
            "The setting {key} was replaced by {replacement}; see list_settings."
        ))
        .into());
    }
    setting_decl(key)
        .ok_or_else(|| Refused(format!("There is no setting {key}; see list_settings.")).into())
}

fn setting_page(key: &str) -> &'static str {
    match key {
        "suggestions" | "you_should_know" | "summary_titles" | "thread_retention_days" => "threads",
        _ => "general",
    }
}

const fn auth_note(status: Option<&artisan_api::McpAuthStatus>) -> &'static str {
    match status {
        Some(artisan_api::McpAuthStatus::NeedsSignIn) => ", needs sign-in (sign_in_mcp_server)",
        Some(artisan_api::McpAuthStatus::SignedIn) => ", signed in",
        Some(artisan_api::McpAuthStatus::NeedsToken) => {
            ", refused without a token: give it an Authorization header with add_mcp_server"
        }
        None => "",
    }
}

pub(crate) fn args<T: DeserializeOwned>(arguments: Value) -> Result<T> {
    serde_json::from_value(arguments)
        .map_err(|error| Refused(format!("Those arguments don't fit: {error}")).into())
}

fn thread_id(value: &str) -> ThreadId {
    let id = value
        .trim()
        .strip_prefix("artisan://thread/")
        .and_then(|rest| rest.trim_end_matches('/').rsplit('/').next())
        .unwrap_or_else(|| value.trim());
    ThreadId::from(id)
}

pub(crate) fn harness(name: &str) -> Result<EngineId> {
    EngineId::ALL
        .into_iter()
        .find(|engine| engine.as_str() == name.to_ascii_lowercase())
        .ok_or_else(|| {
            Refused(format!(
                "There is no harness {name}; available harnesses are {HARNESS}."
            ))
            .into()
        })
}

fn permissions(name: Option<&str>) -> Result<Option<Permissions>> {
    match name {
        None => Ok(None),
        Some("auto") => Ok(Some(Permissions::Auto)),
        Some("full") => Ok(Some(Permissions::Full)),
        Some(other) => Err(Refused(format!("Permissions are auto or full, not {other}.")).into()),
    }
}

#[derive(Deserialize)]
struct Scope {
    thread: Option<String>,
    project: Option<String>,
    harness: Option<String>,
    #[serde(default)]
    kinds: Vec<RecallKind>,
    since_days: Option<f64>,
    #[serde(default)]
    skip_archived: bool,
}

impl Scope {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a day count is fractional; `as` truncates it to whole milliseconds and saturates"
    )]
    fn recall(self, now: artisan_api::Timestamp) -> Result<RecallScope> {
        Ok(RecallScope {
            thread: self.thread.as_deref().map(thread_id),
            project: self.project.map(ProjectId::from),
            engine: self.harness.as_deref().map(harness).transpose()?,
            kinds: self.kinds,
            since: self
                .since_days
                .map(|days| now - (days * 86_400_000.0) as i64),
            until: None,
            skip_archived: self.skip_archived,
        })
    }
}

#[derive(Deserialize)]
struct AnswerAgent {
    agent: String,
    question: String,
    answers: Vec<Option<forge_runs::GivenAnswer>>,
}

#[derive(Deserialize, Default)]
struct Read {
    thread: Option<String>,
    agent: Option<String>,
    item: Option<String>,
    before: Option<u32>,
    after: Option<u32>,
    cursor: Option<u64>,
    limit: Option<u32>,
    #[serde(default)]
    whole: bool,
    #[serde(default)]
    include_output: bool,
}

enum ReadScope<'a> {
    Local(&'a ThreadId),
    Bound(&'a ThreadId),
}

pub async fn read_for_peer(hub: &Hub, thread: &ThreadId, arguments: Value) -> Result<String> {
    read_thread(hub, ReadScope::Bound(thread), args(arguments)?).await
}

async fn read_thread(hub: &Hub, scope: ReadScope<'_>, read: Read) -> Result<String> {
    let store = hub.store();
    let options = Options {
        whole: read.whole,
        output: read.include_output,
    };
    let requested = read.thread.as_deref().map(thread_id);
    let (required, fallback) = match scope {
        ReadScope::Local(caller) => (requested.as_ref(), caller),
        ReadScope::Bound(thread) => (Some(thread), thread),
    };
    let (found, mut items, older) = if let Some(id) = &read.item {
        let before = read.before.unwrap_or(5).min(50);
        let after = read.after.unwrap_or(5).min(50);
        match store
            .item_context(&ItemId::from(id.as_str()), required, before, after)
            .await
            .map_err(forge("read the transcript around the item"))?
        {
            forge_store::ItemContext::MissingThread(thread) => {
                return Err(Refused(format!("There is no thread {thread}.")).into());
            }
            forge_store::ItemContext::MissingItem => {
                let message = match required {
                    Some(thread) => format!("Thread {thread} has no item {id}."),
                    None => format!("There is no item {id}."),
                };
                return Err(Refused(message).into());
            }
            forge_store::ItemContext::Found {
                thread,
                items,
                older,
            } => (*thread, items, older),
        }
    } else {
        let thread = required.unwrap_or(fallback);
        let (found, page) = store
            .thread_transcript(
                thread,
                ItemsQuery {
                    before: read.cursor,
                    after: None,
                    limit: Some(read.limit.unwrap_or(20).clamp(1, 100)),
                },
            )
            .await
            .map_err(forge("read a page of the thread"))?
            .ok_or_else(|| Refused(format!("There is no thread {thread}.")))?;
        let older = page
            .more
            .then(|| page.items.first().map(|item| item.position))
            .flatten();
        (found, page.items, older)
    };
    items.sort_by_key(|item| item.position);
    let header = format!("{}\n\n---\n\n", format::thread(hub, &found));
    let mut out = transcript::render(store, &items, &options, header)
        .await
        .map_err(CallToolError::Render)?;
    match older {
        Some(cursor) => {
            writeln!(out, "---\n\nOlder items: call again with cursor {cursor}.")
                .expect(STRING_WRITE);
        }
        None => out.push_str("---\n\nThat is the start of the thread.\n"),
    }
    Ok(out)
}

pub(crate) async fn approve(
    hub: &Hub,
    caller: &ThreadId,
    tool: &str,
    description: String,
) -> Result<()> {
    hub.ask_approval(caller, tool, description)
        .await
        .map_err(forge("ask the user's approval"))
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per MCP tool, in the order tools() lists them"
)]
pub(crate) async fn call(
    hub: &Hub,
    caller: &ThreadId,
    name: &str,
    arguments: Value,
) -> Result<String> {
    let store = hub.store();
    match name {
        "search_threads" => {
            #[derive(Deserialize)]
            struct Search {
                query: String,
                #[serde(default)]
                include_output: bool,
                limit: Option<u32>,
                cursor: Option<SearchCursor>,
                #[serde(flatten)]
                scope: Scope,
            }
            let search: Search = args(arguments)?;
            let continued = search.cursor.is_some();
            let page = store
                .recall_search(
                    search.scope.recall(hub.store().now())?,
                    search.query,
                    search.include_output,
                    search.limit.unwrap_or(15),
                    search.cursor,
                )
                .await
                .map_err(forge("search the threads"))?;
            Ok(format::with_coverage(
                *store.recall_index().borrow(),
                if page.hits.is_empty() {
                    "No matches.".to_owned()
                } else {
                    format::search(&page, continued)
                },
            ))
        }
        "grep_threads" => {
            #[derive(Deserialize)]
            struct Grep {
                pattern: String,
                #[serde(default)]
                ignore_case: bool,
                #[serde(default)]
                include_output: bool,
                context: Option<u32>,
                max_matches: Option<u32>,
                cursor: Option<GrepCursor>,
                #[serde(flatten)]
                scope: Scope,
            }
            let grep: Grep = args(arguments)?;
            let page = store
                .recall_grep(
                    grep.scope.recall(hub.store().now())?,
                    GrepQuery {
                        pattern: grep.pattern,
                        ignore_case: grep.ignore_case,
                        output: grep.include_output,
                        context: grep.context.unwrap_or(0),
                        max_matches: grep.max_matches,
                        cursor: grep.cursor,
                    },
                )
                .await
                .map_err(forge("grep the threads"))?;
            Ok(format::with_coverage(
                *store.recall_index().borrow(),
                if page.matches.is_empty() && page.next.is_none() {
                    "No matches.".to_owned()
                } else {
                    format::grep(&page)
                },
            ))
        }
        "read_thread" => read_thread(hub, ReadScope::Local(caller), args(arguments)?).await,
        "find_threads_touching_files" => {
            #[derive(Deserialize)]
            struct Touching {
                path: String,
                project: Option<String>,
                limit: Option<u32>,
            }
            let touching: Touching = args(arguments)?;
            let touches = store
                .recall_touching(
                    RecallScope {
                        project: touching.project.map(ProjectId::from),
                        ..RecallScope::default()
                    },
                    touching.path,
                    touching.limit.unwrap_or(30),
                )
                .await
                .map_err(forge("find the threads touching the path"))?;
            Ok(format::with_coverage(
                *store.recall_index().borrow(),
                if touches.is_empty() {
                    "No thread touched a matching path.".to_owned()
                } else {
                    format::touches(&touches)
                },
            ))
        }
        "create_thread" => {
            #[derive(Deserialize)]
            struct Create {
                title: String,
                #[serde(default)]
                prompt: String,
                project: Option<String>,
                harness: Option<String>,
                model: Option<String>,
                effort: Option<String>,
                speed: Option<String>,
                variant: Option<String>,
                context_window: Option<u64>,
                options: Option<serde_json::Map<String, Value>>,
                permissions: Option<String>,
                #[serde(default)]
                images: Vec<String>,
            }
            let create: Create = args(arguments)?;
            let images = crate::images::attach(hub, &create.images).await?;
            let (thread, warnings) = hub
                .start_thread(
                    caller,
                    create.project.map(ProjectId::from),
                    SpawnAgent {
                        task: create.title,
                        prompt: create.prompt,
                        harness: create.harness.as_deref().map(harness).transpose()?,
                        model: create.model,
                        effort: create.effort,
                        speed: create.speed,
                        variant: create.variant,
                        context_window: create.context_window,
                        options: create.options,
                        permissions: permissions(create.permissions.as_deref())?,
                        background: false,
                        images,
                    },
                )
                .await
                .map_err(forge("start the thread"))?;
            let mut out = format!("Started {}", format::thread(hub, &thread));
            format::warnings(&mut out, &warnings);
            Ok(out)
        }
        "cancel_thread" => {
            #[derive(Deserialize)]
            struct Cancel {
                thread: String,
            }
            let cancel: Cancel = args(arguments)?;
            let thread = thread_id(&cancel.thread);
            if &thread == caller {
                return Err(
                    Refused("That's this thread; to stop, end your turn.".to_owned()).into(),
                );
            }
            let target = store
                .thread(&thread)
                .await
                .map_err(forge("load the thread"))?
                .ok_or_else(|| Refused(format!("There is no thread {thread}.")))?;
            hub.cancel(&thread)
                .await
                .map_err(forge("stop the thread"))?;
            Ok(format!("Stopped {}", format::thread(hub, &target)))
        }
        "update_thread" => {
            #[derive(Deserialize)]
            struct Update {
                thread: Option<String>,
                title: Option<String>,
                archived: Option<bool>,
                settled: Option<bool>,
                unread: Option<bool>,
                harness: Option<String>,
                model: Option<String>,
                effort: Option<String>,
                speed: Option<String>,
                variant: Option<String>,
                context_window: Option<u64>,
                options: Option<serde_json::Map<String, Value>>,
                permissions: Option<String>,
            }
            let update: Update = args(arguments)?;
            let change = ConfigChange {
                harness: update.harness.as_deref().map(harness).transpose()?,
                model: update.model,
                effort: update.effort,
                speed: update.speed,
                variant: update.variant,
                context_window: update.context_window,
                options: update.options,
                permissions: permissions(update.permissions.as_deref())?,
            };
            let thread = update
                .thread
                .as_deref()
                .map_or_else(|| caller.clone(), thread_id);
            let missing =
                || CallToolError::Refused(Refused(format!("There is no thread {thread}.")));
            let vanished = || CallToolError::Vanished {
                thread: thread.clone(),
            };
            let load = async || {
                store
                    .thread(&thread)
                    .await
                    .map_err(forge("load the thread"))?
                    .ok_or_else(missing)
            };
            let mut current = if update.title.is_some() || update.archived.is_some() {
                let title = update.title.map(|title| title.trim().to_owned());
                if title
                    .as_ref()
                    .is_some_and(|text| text.len() > forge_store::MAX_TITLE_BYTES)
                {
                    load().await?;
                }
                Some(
                    store
                        .update_thread(
                            &thread,
                            UpdateThread {
                                title,
                                archived: update.archived,
                                ..UpdateThread::default()
                            },
                        )
                        .await
                        .map_err(forge("update the thread"))?
                        .ok_or_else(missing)?,
                )
            } else {
                None
            };
            if update.settled == Some(true) {
                let observed = match current {
                    Some(edited) => edited.activity_seq,
                    None => load().await?.activity_seq,
                };
                current = Some(
                    store
                        .settle_thread(&thread, observed)
                        .await
                        .map_err(forge("settle the thread"))?
                        .ok_or_else(vanished)?,
                );
            }
            if update.unread == Some(true) {
                current = Some(
                    store
                        .mark_unread(&thread)
                        .await
                        .map_err(forge("mark the thread unread"))?
                        .ok_or_else(|| {
                            if current.is_some() {
                                vanished()
                            } else {
                                missing()
                            }
                        })?,
                );
            }
            let (current, warnings) = if change.is_empty() {
                let saved = match current {
                    Some(edited) => edited,
                    None => load().await?,
                };
                (saved, Vec::new())
            } else {
                hub.reconfigure_thread(caller, &thread, change)
                    .await
                    .map_err(forge("change the thread's settings"))?
            };
            let mut out = format!("Now {}", format::thread(hub, &current));
            format::warnings(&mut out, &warnings);
            Ok(out)
        }
        "message_thread" => {
            #[derive(Deserialize)]
            struct Message {
                thread: String,
                text: String,
                #[serde(default)]
                images: Vec<String>,
                #[serde(default)]
                interrupt: bool,
            }
            let message: Message = args(arguments)?;
            let images = crate::images::attach(hub, &message.images).await?;
            let thread = hub
                .message_thread(
                    caller,
                    &thread_id(&message.thread),
                    ThreadMessage {
                        text: message.text,
                        images,
                        steer: if message.interrupt {
                            artisan_api::Steer::Interrupt
                        } else {
                            artisan_api::Steer::Queue
                        },
                    },
                )
                .await
                .map_err(forge("message the thread"))?;
            Ok(format!("Sent to {}", format::thread(hub, &thread)))
        }
        "list_requests" => {
            let mut out = String::new();
            for request in store
                .pending_requests()
                .await
                .map_err(forge("list what waits on the user"))?
            {
                let what = match request.kind {
                    forge_store::RequestKind::Question => "question",
                    forge_store::RequestKind::Approval => "approval",
                };
                if !out.is_empty() {
                    out.push('\n');
                }
                write!(
                    out,
                    "- A {what} in **{}** `{}`",
                    request
                        .thread_title
                        .as_deref()
                        .unwrap_or("an untitled thread"),
                    request.id
                )
                .expect(STRING_WRITE);
            }
            if out.is_empty() {
                return Ok("Nothing waits on the user.".to_owned());
            }
            Ok(out)
        }
        "list_harnesses" => {
            let mut out = String::new();
            let engines = hub.engines();
            for engine in EngineId::ALL {
                let installed = matches!(
                    engines.install_state(engine),
                    InstallState::Installed { .. }
                );
                let listing = engines.cached_listing(engine);
                let discovery = engines.discovery_state(engine);
                let sign_in = match engines.sign_in_state(engine) {
                    SignInState::SignedIn { .. } => "signed in",
                    SignInState::SignedOut => "signed out",
                    SignInState::LoggingIn { .. } => "signing in",
                    SignInState::Unknown | SignInState::Failed { .. } => "sign-in unknown",
                };
                writeln!(
                    out,
                    "### {} (`{engine}`)\n\n{}{}\n",
                    engine.display_name(),
                    if installed { sign_in } else { "not installed" },
                    listing
                        .default
                        .as_deref()
                        .map_or_default(|model| format!(" · new threads start on `{model}`")),
                )
                .expect(STRING_WRITE);
                writeln!(out, "{}\n", discovery.description(hub.store().now()))
                    .expect(STRING_WRITE);
                if !installed || listing.models.is_empty() {
                    continue;
                }
                out.push_str(
                    &format::models(&listing.models)
                        .map_err(|source| CallToolError::Models { engine, source })?,
                );
            }
            Ok(out.trim_end().to_owned())
        }
        "spawn_agent" => {
            #[derive(Deserialize)]
            struct Spawn {
                task: String,
                prompt: String,
                harness: Option<String>,
                model: Option<String>,
                effort: Option<String>,
                speed: Option<String>,
                variant: Option<String>,
                context_window: Option<u64>,
                options: Option<serde_json::Map<String, Value>>,
                permissions: Option<String>,
                #[serde(default)]
                background: bool,
                #[serde(default)]
                images: Vec<String>,
            }
            let spawn: Spawn = args(arguments)?;
            let spawn_background = spawn.background;
            let images = crate::images::attach(hub, &spawn.images).await?;
            let info = hub
                .spawn_agent(
                    caller,
                    SpawnAgent {
                        task: spawn.task,
                        prompt: spawn.prompt,
                        harness: spawn.harness.as_deref().map(harness).transpose()?,
                        model: spawn.model,
                        effort: spawn.effort,
                        speed: spawn.speed,
                        variant: spawn.variant,
                        context_window: spawn.context_window,
                        options: spawn.options,
                        permissions: permissions(spawn.permissions.as_deref())?,
                        background: spawn.background,
                        images,
                    },
                )
                .await
                .map_err(forge("start the agent"))?;
            let mut out = format!("Started {}", format::agent(&info));
            out.push_str(if spawn_background {
                "\nIts result arrives as a message when it finishes."
            } else {
                "\nWait for it with wait_for_agents."
            });
            Ok(out)
        }
        "wait_for_agents" => {
            #[derive(Deserialize)]
            struct Wait {
                agents: Vec<String>,
                #[serde(default)]
                any: bool,
                timeout_seconds: Option<u64>,
            }
            let wait: Wait = args(arguments)?;
            let agents = hub
                .wait_agents(
                    caller,
                    &wait.agents,
                    wait.any,
                    Duration::from_secs(wait.timeout_seconds.unwrap_or(300)),
                )
                .await
                .map_err(forge("wait for the agents"))?;
            Ok(format::agents(&agents))
        }
        "message_agent" => {
            #[derive(Deserialize)]
            struct Message {
                agent: String,
                text: String,
                #[serde(default)]
                images: Vec<String>,
            }
            let message: Message = args(arguments)?;
            let images = crate::images::attach(hub, &message.images).await?;
            let info = hub
                .message_agent(
                    caller,
                    &message.agent,
                    ThreadMessage {
                        text: message.text,
                        images,
                        steer: artisan_api::Steer::Queue,
                    },
                )
                .await
                .map_err(forge("message the agent"))?;
            Ok(format!("Sent to {}", format::agent(&info)))
        }
        "answer_agent" => {
            let answer: AnswerAgent = args(arguments)?;
            let info = hub
                .answer_agent(
                    caller,
                    &answer.agent,
                    &ItemId::from(answer.question.as_str()),
                    answer.answers,
                )
                .await
                .map_err(forge("answer the agent"))?;
            Ok(format!("Answered {}", format::agent(&info)))
        }
        "read_agent" => {
            let read: Read = args(arguments)?;
            let agent = read
                .agent
                .clone()
                .ok_or_else(|| Refused("Name the agent to read.".to_owned()))?;
            let info = hub
                .agent_status(caller, &agent)
                .await
                .map_err(forge("read the agent"))?;
            read_thread(hub, ReadScope::Bound(&info.thread), read).await
        }
        "cancel_agent" => {
            #[derive(Deserialize)]
            struct Cancel {
                agent: String,
            }
            let cancel: Cancel = args(arguments)?;
            let info = hub
                .cancel_agent(caller, &cancel.agent)
                .await
                .map_err(forge("stop the agent"))?;
            Ok(format::agent(&info))
        }
        "list_agents" => {
            let agents = hub.agents(caller).await.map_err(forge("list the agents"))?;
            if agents.is_empty() {
                return Ok("This thread has started no agents.".to_owned());
            }
            Ok(format::agents(&agents))
        }
        "list_settings" => {
            let mut out = String::from("| Setting | Key | Value |\n|---|---|---|\n");
            let declarations = artisan_api::SETTINGS
                .iter()
                .filter(|decl| artisan_api::superseded_setting(decl.key).is_none());
            let keys: Vec<_> = declarations
                .clone()
                .filter(|decl| decl.owner == SettingOwner::Forge)
                .map(|decl| decl.key)
                .collect();
            let mut saved = store
                .settings(&keys)
                .await
                .map_err(forge("list Forge settings"))?;
            let editor_keys = declarations
                .clone()
                .filter(|decl| decl.owner == SettingOwner::Editor)
                .map(|decl| decl.key);
            let mut editor = listed_editor_settings(hub, editor_keys).await?.into_iter();
            for decl in declarations {
                let value = match decl.owner {
                    SettingOwner::Forge => Some(
                        saved
                            .remove(decl.key)
                            .unwrap_or_else(|| decl.default_value()),
                    ),
                    SettingOwner::Editor => editor.next(),
                };
                let allowed = match &decl.kind {
                    artisan_api::SettingKind::SubagentLimit => {
                        "positive integer or null for unlimited".to_owned()
                    }
                    artisan_api::SettingKind::Bool => "true or false".to_owned(),
                    artisan_api::SettingKind::SystemSwitch if decl.key == artisan_api::CURATED_MODELS_KEY => {
                        "true, false or null to restore individual choices".to_owned()
                    }
                    artisan_api::SettingKind::SystemSwitch => {
                        "true, false or null to follow the system".to_owned()
                    }
                    artisan_api::SettingKind::RemoteDesktops => "remote desktop preferences with quality, limit, actual, keyboard and bindings".to_owned(),
                    artisan_api::SettingKind::Daemon => "a Daemon assistant profile".to_owned(),
                    artisan_api::SettingKind::ModelCustomizations => {
                        "versioned model customization object: {version: 1, rules: [...]}"
                            .to_owned()
                    }
                    artisan_api::SettingKind::Text { hint } => (*hint).to_owned(),
                    artisan_api::SettingKind::Options { values } => values
                        .iter()
                        .map(|value| format!("\"{value}\""))
                        .collect::<Vec<_>>()
                        .join(", "),
                    artisan_api::SettingKind::Choice { values } => values
                        .iter()
                        .map(|value| {
                            value.map_or_else(|| "null".to_owned(), |value| value.to_string())
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                };
                writeln!(
                    out,
                    "| **{}**: {} | `{}` | {} |",
                    decl.label,
                    format::cell(decl.description),
                    decl.key,
                    value.map_or_else(
                        || "the Editor isn't open".to_owned(),
                        |value| format!("`{value}` ({allowed})")
                    ),
                )
                .expect(STRING_WRITE);
            }
            Ok(out)
        }
        "get_setting" => {
            #[derive(Deserialize)]
            struct Get {
                key: String,
            }
            let get: Get = args(arguments)?;
            let decl = current_setting(&get.key)?;
            let value = match decl.owner {
                SettingOwner::Forge => store
                    .setting(decl.key)
                    .await
                    .map_err(forge("read the setting"))?
                    .unwrap_or_else(|| decl.default_value()),
                SettingOwner::Editor => hub
                    .call_editor(EditorCall::SettingGet {
                        key: get.key,
                        also: Vec::new(),
                    })
                    .await
                    .map_err(forge("read the setting from the Editor"))?,
            };
            Ok(format!("{} (`{}`) is `{value}`.", decl.label, decl.key))
        }
        "set_setting" => {
            #[derive(Deserialize)]
            struct Set {
                key: String,
                value: Value,
                #[serde(default)]
                navigate_user: bool,
            }
            let set: Set = args(arguments)?;
            let decl = current_setting(&set.key)?;
            decl.check(&set.value)
                .map_err(|error| Refused(error.to_string()))?;
            if decl.needs_approval {
                approve(
                    hub,
                    caller,
                    name,
                    format!("Set {} to {}", decl.label, set.value),
                )
                .await?;
            }
            match decl.owner {
                SettingOwner::Forge => {
                    store
                        .set_setting(set.key.clone(), set.value.clone())
                        .await
                        .map_err(forge("save the setting"))?;
                }
                SettingOwner::Editor => {
                    hub.call_editor(EditorCall::SettingSet {
                        key: set.key.clone(),
                        value: set.value.clone(),
                    })
                    .await
                    .map_err(forge("save the setting in the Editor"))?;
                }
            }
            let note = navigate_if_asked(hub, set.navigate_user, setting_page(&set.key)).await;
            if decl.key == artisan_api::CURATED_MODELS_KEY && set.value.is_null() {
                return Ok(format!(
                    "The model picker now follows show_all_models and hide_bad_model_options.{note}"
                ));
            }
            Ok(format!(
                "{} (`{}`) is now `{}`.{note}",
                decl.label, set.key, set.value
            ))
        }
        "list_hosts" => {
            let hosts = editor_hosts(hub).await?;
            let lines: Vec<String> = hosts
                .into_iter()
                .map(|host| {
                    let states: Vec<&str> = [
                        host.connected.then_some("connected"),
                        host.is_caller.then_some("this thread's host"),
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    format!(
                        "- **{}**, {}{} `{}`",
                        host.name,
                        host.address,
                        if states.is_empty() {
                            String::new()
                        } else {
                            format!(", {}", states.join(", "))
                        },
                        host.id,
                    )
                })
                .collect();
            Ok(if lines.is_empty() {
                "No hosts.".to_owned()
            } else {
                lines.join("\n")
            })
        }
        "remove_host" => {
            #[derive(Deserialize)]
            struct Remove {
                host: String,
            }
            let remove: Remove = args(arguments)?;
            approve(
                hub,
                caller,
                name,
                format!("Unpair the host {}", remove.host),
            )
            .await?;
            hub.call_editor(EditorCall::HostRemove {
                host: remove.host.clone(),
            })
            .await
            .map_err(forge("unpair the host in the Editor"))?;
            Ok(format!("Unpaired {}.", remove.host))
        }
        "switch_host" => {
            #[derive(Deserialize)]
            struct Switch {
                host: String,
            }
            let switch: Switch = args(arguments)?;
            hub.call_editor(EditorCall::HostSwitch {
                host: switch.host.clone(),
            })
            .await
            .map_err(forge("switch the Editor host"))?;
            Ok(format!("The Editor is on {} now.", switch.host))
        }
        "list_projects" => {
            let projects = store.projects().await.map_err(forge("load the projects"))?;
            if projects.is_empty() {
                return Ok("No projects.".to_owned());
            }
            Ok(projects
                .iter()
                .map(|project| {
                    format!("- **{}** `{}` `{}`", project.name, project.path, project.id)
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        "add_project" => {
            #[derive(Deserialize)]
            struct Add {
                path: String,
                name: Option<String>,
            }
            let add: Add = args(arguments)?;
            if !std::path::Path::new(&add.path).is_dir() {
                return Err(Refused(format!("{} is not a folder on this host.", add.path)).into());
            }
            approve(
                hub,
                caller,
                name,
                format!("Add {} as a project in Artisan", add.path),
            )
            .await?;
            let project = store
                .create_project(artisan_api::CreateProject {
                    id: ProjectId::new(),
                    path: add.path,
                    name: add.name,
                })
                .await
                .map_err(forge("add the project"))?;
            Ok(format!(
                "Added **{}** `{}` `{}`",
                project.name, project.path, project.id
            ))
        }
        "remove_project" => {
            #[derive(Deserialize)]
            struct Remove {
                project: String,
            }
            let remove: Remove = args(arguments)?;
            let id = ProjectId::from(remove.project);
            let project = store
                .project(&id)
                .await
                .map_err(forge("load the project"))?
                .ok_or_else(|| Refused(format!("There is no project {id}.")))?;
            approve(
                hub,
                caller,
                name,
                format!(
                    "Remove the project {} ({}) from Artisan; the folder stays",
                    project.name, project.path
                ),
            )
            .await?;
            store
                .remove_project(&id)
                .await
                .map_err(forge("remove the project"))?;
            Ok(format!("Removed {}.", project.name))
        }
        "list_mcp_servers" => {
            let servers = mcp_servers(hub).await?;
            if servers.is_empty() {
                return Ok("No MCP servers besides Artisan's own.".to_owned());
            }
            let auth = hub
                .mcp()
                .auth()
                .await
                .map_err(forge("read the MCP sign-in states"))?;
            Ok(servers
                .iter()
                .map(|server| {
                    let target = listed_destination(server);
                    let env = if server.env.is_empty() {
                        String::new()
                    } else {
                        let keys: Vec<&str> = server.env.keys().map(String::as_str).collect();
                        format!(", env {}", keys.join(", "))
                    };
                    let headers = if server.headers.is_empty() {
                        String::new()
                    } else {
                        format!(", headers {}", servers::header_names(server))
                    };
                    format!(
                        "- **{}** `{target}`{env}{headers}{}{}{}",
                        server.name,
                        if server.sse { ", sse" } else { "" },
                        if server.disabled { ", off" } else { "" },
                        auth_note(auth.get(&server.name))
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        "add_mcp_server" => {
            let add: servers::Add = args(arguments)?;
            let (added, navigate_user) = (add.name.clone(), add.navigate_user);
            if OWN_SERVERS.contains(&added.as_str()) {
                return Err(
                    Refused("That name is one of Artisan's own servers.".to_owned()).into(),
                );
            }
            let previous = mcp_servers(hub)
                .await?
                .into_iter()
                .find(|server| server.name == added);
            let server = add.server(previous.as_ref())?;
            let what = server
                .url
                .clone()
                .unwrap_or_else(|| format!("{} {}", server.command, server.args.join(" ")));
            let headers = if server.headers.is_empty() {
                String::new()
            } else {
                format!(", sending the headers {}", servers::header_names(&server))
            };
            let off = if server.disabled { ", turned off" } else { "" };
            approve(
                hub,
                caller,
                name,
                format!("Give every harness the MCP server {added} ({what}){headers}{off}"),
            )
            .await?;
            let saved_off = server.disabled;
            let servers = hub
                .mcp()
                .mutate(McpMutation::Upsert { previous, server })
                .await
                .map_err(forge("save the MCP servers"))?;
            hub.mcp().check_auth().await;
            let sign_in = match hub
                .mcp()
                .auth()
                .await
                .map_err(forge("read the MCP sign-in states"))?
                .get(&added)
            {
                Some(artisan_api::McpAuthStatus::NeedsSignIn) => {
                    " It needs a sign-in first: sign_in_mcp_server."
                }
                Some(artisan_api::McpAuthStatus::NeedsToken) => {
                    " It refuses without a token: call add_mcp_server again with an Authorization header."
                }
                Some(artisan_api::McpAuthStatus::SignedIn) | None => "",
            };
            let state = if saved_off {
                format!(" {added} is off; set_mcp_server_enabled turns it on.")
            } else {
                String::new()
            };
            let note = navigate_if_asked(hub, navigate_user, "extensions").await;
            Ok(format!(
                "{} MCP servers; new threads get them.{state}{sign_in}{note}",
                servers.len()
            ))
        }
        "set_mcp_server_enabled" => {
            #[derive(Deserialize)]
            struct Enable {
                name: String,
                enabled: bool,
            }
            let enable: Enable = args(arguments)?;
            let previous = mcp_servers(hub)
                .await?
                .into_iter()
                .find(|server| server.name == enable.name)
                .ok_or_else(|| Refused(format!("There is no MCP server {}.", enable.name)))?;
            let state = if enable.enabled { "on" } else { "off" };
            if previous.disabled != enable.enabled {
                return Ok(format!("{} is already {state}.", enable.name));
            }
            approve(
                hub,
                caller,
                name,
                format!(
                    "Turn the MCP server {} {state} in every harness",
                    enable.name
                ),
            )
            .await?;
            let server = McpServer {
                disabled: !enable.enabled,
                ..previous.clone()
            };
            hub.mcp()
                .mutate(McpMutation::Upsert {
                    previous: Some(previous),
                    server,
                })
                .await
                .map_err(forge("save the MCP servers"))?;
            hub.mcp().check_auth().await;
            Ok(format!(
                "{} is {state}; new threads follow it.",
                enable.name
            ))
        }
        "remove_mcp_server" => {
            #[derive(Deserialize)]
            struct Remove {
                name: String,
            }
            let remove: Remove = args(arguments)?;
            let previous = mcp_servers(hub)
                .await?
                .into_iter()
                .find(|server| server.name == remove.name)
                .ok_or_else(|| Refused(format!("There is no MCP server {}.", remove.name)))?;
            approve(
                hub,
                caller,
                name,
                format!("Remove the MCP server {} from every harness", remove.name),
            )
            .await?;
            hub.mcp()
                .mutate(McpMutation::Remove { previous })
                .await
                .map_err(forge("save the MCP servers"))?;
            hub.mcp().check_auth().await;
            Ok(format!("Removed {}.", remove.name))
        }
        "sign_in_mcp_server" => {
            #[derive(Deserialize)]
            struct SignIn {
                name: String,
                #[serde(default)]
                navigate_user: bool,
            }
            let sign_in: SignIn = args(arguments)?;
            let started = hub
                .call_editor(EditorCall::McpSignIn {
                    server: sign_in.name.clone(),
                    navigate_user: sign_in.navigate_user,
                })
                .await
                .map_err(forge("start the MCP sign-in in the Editor"))?;
            let SignInStarted { authorize_url: url } = editor_reply("sign_in_mcp_server", started)?;
            Ok(if sign_in.navigate_user {
                format!(
                    "Opened {}'s sign-in page in the user's browser and its card in Settings → Extensions. Once they approve, new threads get its tools. If the page didn't open, the link is {url}",
                    sign_in.name
                )
            } else {
                format!(
                    "Give the user this link to sign in to {}: {url}\nOnce they approve it in their browser, new threads get its tools. The Sign in button on its card in Settings → Extensions does the same.",
                    sign_in.name
                )
            })
        }
        "sign_out_mcp_server" => {
            #[derive(Deserialize)]
            struct SignOut {
                name: String,
            }
            let sign_out: SignOut = args(arguments)?;
            if !mcp_servers(hub)
                .await?
                .iter()
                .any(|server| server.name == sign_out.name)
            {
                return Err(Refused(format!("There is no MCP server {}.", sign_out.name)).into());
            }
            let signed_in = hub
                .mcp()
                .auth()
                .await
                .map_err(forge("read the MCP sign-in states"))?
                .get(&sign_out.name)
                == Some(&artisan_api::McpAuthStatus::SignedIn);
            if !signed_in {
                return Err(Refused(format!("{} is not signed in.", sign_out.name)).into());
            }
            approve(
                hub,
                caller,
                name,
                format!("Sign out of the MCP server {}", sign_out.name),
            )
            .await?;
            hub.mcp()
                .sign_out(&sign_out.name)
                .await
                .map_err(forge("sign out of the MCP server"))?;
            Ok(format!(
                "Signed out of {}. sign_in_mcp_server signs in again.",
                sign_out.name
            ))
        }
        "list_skills" => {
            let skills = hub
                .extensions()
                .skill_catalog()
                .await
                .map_err(forge("list the skills"))?;
            if skills.is_empty() {
                return Ok("No skills.".to_owned());
            }
            Ok(skills
                .iter()
                .map(|skill| {
                    format!(
                        "- **{}** · {} `{}`{}",
                        skill.name,
                        match (skill.origin, skill.enabled) {
                            (artisan_api::SkillOrigin::Discovered, _) =>
                                "found in a harness, not managed (adopt_skill or discard_skill)",
                            (
                                artisan_api::SkillOrigin::FirstParty
                                | artisan_api::SkillOrigin::User,
                                true,
                            ) => "on",
                            (
                                artisan_api::SkillOrigin::FirstParty
                                | artisan_api::SkillOrigin::User,
                                false,
                            ) => "off",
                        },
                        skill.id,
                        if skill.description.is_empty() {
                            String::new()
                        } else {
                            format!("\n  {}", format::cell(&skill.description))
                        },
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        "set_skill_enabled" => {
            #[derive(Deserialize)]
            struct Enable {
                id: String,
                enabled: bool,
            }
            let enable: Enable = args(arguments)?;
            hub.extensions()
                .switch_skill(&enable.id, enable.enabled)
                .await
                .map_err(forge("switch the skill"))?;
            Ok(format!(
                "{} is {}.",
                enable.id,
                if enable.enabled { "on" } else { "off" }
            ))
        }
        "install_skill" => {
            #[derive(Deserialize)]
            struct Install {
                path: String,
                #[serde(default)]
                replace: bool,
            }
            let install: Install = args(arguments)?;
            let description = if install.replace {
                format!("Replace a skill with the one in {}", install.path)
            } else {
                format!("Install the skill in {} for every harness", install.path)
            };
            approve(hub, caller, name, description).await?;
            let skill = hub
                .extensions()
                .install_skill(install.path.into(), install.replace)
                .await
                .map_err(forge("install the skill"))?;
            Ok(format!(
                "Installed {skill} for every harness. New threads get it."
            ))
        }
        "get_global_prompt" => {
            let prompt = hub
                .extensions()
                .global_prompt()
                .await
                .map_err(forge("load the global prompt"))?;
            Ok(if prompt.text.trim().is_empty() {
                "The global prompt is empty.".to_owned()
            } else {
                prompt.text
            })
        }
        "set_global_prompt" => {
            #[derive(Deserialize)]
            struct Set {
                text: String,
                #[serde(default)]
                navigate_user: bool,
            }
            let set: Set = args(arguments)?;
            let navigate_user = set.navigate_user;
            let current = hub
                .extensions()
                .global_prompt()
                .await
                .map_err(forge("load the global prompt"))?;
            approve(
                hub,
                caller,
                name,
                format!(
                    "Replace the global prompt every harness reads ({} characters)",
                    set.text.chars().count()
                ),
            )
            .await?;
            let saved = hub
                .extensions()
                .save_global_prompt(artisan_api::SavePrompt {
                    base_version: current.version,
                    text: set.text,
                })
                .await
                .map_err(forge("save the global prompt"))?;
            let note = navigate_if_asked(hub, navigate_user, "global-prompt").await;
            Ok(format!("Saved version {}.{note}", saved.version))
        }
        "set_harness_default_model" => {
            #[derive(Deserialize)]
            struct Default {
                harness: String,
                model: String,
                #[serde(default)]
                navigate_user: bool,
            }
            let default: Default = args(arguments)?;
            let engine = harness(&default.harness)?;
            let model = hub
                .engines()
                .cached_listing(engine)
                .models
                .iter()
                .find(|model| model.id == default.model)
                .cloned()
                .ok_or_else(|| {
                    Refused(format!(
                        "{} has no model {}; see list_models.",
                        engine.display_name(),
                        default.model
                    ))
                })?;
            store
                .set_default_model(engine, model)
                .await
                .map_err(forge("save the default model"))?;
            let page = format!("engines/{}", engine.as_str());
            let note = navigate_if_asked(hub, default.navigate_user, &page).await;
            Ok(format!(
                "New {} threads start on {}.{note}",
                engine.display_name(),
                default.model
            ))
        }
        "install_harness" => {
            #[derive(Deserialize)]
            struct Install {
                harness: String,
                #[serde(default)]
                navigate_user: bool,
            }
            let install: Install = args(arguments)?;
            let engine = harness(&install.harness)?;
            approve(
                hub,
                caller,
                name,
                format!("Install or update {}", engine.display_name()),
            )
            .await?;
            let background = hub.clone();
            tokio::spawn(async move {
                let engines = background.engines().clone();
                match engines.install(engine).await {
                    Ok(_) => {
                        if let Err(error) = background.extensions().reconcile_global_prompt().await
                        {
                            tracing::warn!(%engine, "reconcile prompt after install: {error:#}");
                        }
                        if let Err(error) = background.extensions().reconcile_skills().await {
                            tracing::warn!(%engine, "reconcile skills after install: {error:#}");
                        }
                        engines.refresh(engine).await;
                    }
                    Err(error) => tracing::warn!(%engine, "installing for an agent: {error:#}"),
                }
            });
            let page = format!("engines/{}", engine.as_str());
            let note = navigate_if_asked(hub, install.navigate_user, &page).await;
            Ok(format!(
                "Installing {}; list_harnesses shows when it's ready.{note}",
                engine.display_name()
            ))
        }
        "open_thread" => {
            #[derive(Deserialize)]
            struct Open {
                thread: String,
            }
            let open: Open = args(arguments)?;
            let thread = thread_id(&open.thread);
            hub.call_editor(EditorCall::OpenThread {
                thread: thread.clone(),
            })
            .await
            .map_err(forge("open the thread in the Editor"))?;
            let title = store
                .thread(&thread)
                .await
                .map_err(forge("load the thread"))?
                .and_then(|thread| thread.title);
            Ok(format!(
                "Opened **{}**.",
                title.as_deref().unwrap_or("the thread")
            ))
        }
        "open_settings" => {
            #[derive(Deserialize)]
            struct Open {
                page: String,
            }
            let open: Open = args(arguments)?;
            hub.call_editor(EditorCall::OpenSettings {
                page: open.page.clone(),
            })
            .await
            .map_err(forge("open the settings in the Editor"))?;
            Ok(format!("Opened settings: {}.", open.page))
        }
        _ => Err(Refused(format!("Unknown tool {name}")).into()),
    }
}

const REDACTED: &str = "<redacted>";

const SECRET_WORDS: [&str; 12] = [
    "key",
    "token",
    "secret",
    "password",
    "passwd",
    "auth",
    "credential",
    "cookie",
    "session",
    "bearer",
    "header",
    "private",
];

const SECRET_PREFIXES: [&str; 8] = [
    "sk-",
    "ghp_",
    "gho_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "akia",
    "bearer ",
];

fn listed_destination(server: &McpServer) -> String {
    server.url.as_deref().map_or_else(
        || {
            std::iter::once(server.command.clone())
                .chain(redacted_args(&server.args))
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        },
        sanitized_url,
    )
}

fn sanitized_url(written: &str) -> String {
    url::Url::parse(written).map_or_else(
        |_| REDACTED.to_owned(),
        |url| {
            let host = url.host_str().unwrap_or_default();
            let port = url.port().map_or_default(|port| format!(":{port}"));
            let path: Vec<&str> = url
                .path()
                .split('/')
                .map(|segment| {
                    if looks_like_token(segment) {
                        REDACTED
                    } else {
                        segment
                    }
                })
                .collect();
            format!("{}://{host}{port}{}", url.scheme(), path.join("/"))
        },
    )
}

const TOKEN_CHARACTERS: usize = 20;

fn looks_like_token(text: &str) -> bool {
    text.len() >= TOKEN_CHARACTERS
        && text.bytes().any(|byte| byte.is_ascii_digit())
        && text.bytes().any(|byte| byte.is_ascii_alphabetic())
        && text.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'+' | b'=' | b'%')
        })
}

fn names_secret(key: &str) -> bool {
    let key = key.trim_start_matches('-').to_ascii_lowercase();
    !key.is_empty() && SECRET_WORDS.iter().any(|word| key.contains(word))
}

fn looks_secret(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    SECRET_PREFIXES
        .iter()
        .any(|prefix| value.starts_with(prefix))
}

fn redacted_arg(arg: &str) -> String {
    if arg.contains("://") {
        return sanitized_url(arg);
    }
    if looks_secret(arg) || looks_like_token(arg) {
        return REDACTED.to_owned();
    }
    for separator in ['=', ':'] {
        if let Some((key, _)) = arg.split_once(separator)
            && names_secret(key)
        {
            return format!("{key}{separator}{REDACTED}");
        }
    }
    arg.to_owned()
}

fn redacted_args(args: &[String]) -> Vec<String> {
    let mut shown = Vec::with_capacity(args.len());
    let mut value_is_secret = false;
    for arg in args {
        if value_is_secret {
            shown.push(REDACTED.to_owned());
            value_is_secret = false;
            continue;
        }
        let flag = arg.starts_with('-') && !arg.contains('=');
        value_is_secret = flag && names_secret(arg);
        shown.push(redacted_arg(arg));
    }
    shown
}

async fn mcp_servers(hub: &Hub) -> Result<Vec<McpServer>> {
    hub.store()
        .setting("mcp_servers")
        .await
        .map_err(forge("read the MCP servers"))?
        .map_or_else(
            || Ok(Vec::new()),
            |value| serde_json::from_value(value).map_err(CallToolError::McpServers),
        )
}
