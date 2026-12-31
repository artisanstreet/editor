use forge_mcp::Tool;
use serde_json::{Value, json};

pub(super) const LONGEST_WAIT: u64 = 45;

fn host() -> Value {
    json!({ "type": "string", "description": "A computer's name or id from list_hosts." })
}

fn thread() -> Value {
    json!({ "type": "string", "description": "An artisan://thread/... link from another tool." })
}

const fn reads(
    name: &'static str,
    description: &'static str,
    properties: fn() -> Value,
    required: &'static [&'static str],
) -> Tool {
    Tool {
        name,
        description,
        properties,
        required,
        output_schema: None,
        read_only: true,
        destructive: false,
    }
}

const fn acts(
    name: &'static str,
    description: &'static str,
    properties: fn() -> Value,
    required: &'static [&'static str],
    destructive: bool,
) -> Tool {
    Tool {
        name,
        description,
        properties,
        required,
        output_schema: None,
        read_only: false,
        destructive,
    }
}

pub(super) fn all() -> Vec<Tool> {
    [reading(), acting()].concat()
}

fn reading() -> Vec<Tool> {
    vec![
        reads(
            "list_hosts",
            "The user's computers that run Artisan. The other tools take their names as `host`.",
            || json!({}),
            &[],
        ),
        reads(
            "list_projects",
            "The projects (folders with code) on every computer, or on one. create_thread needs one of these.",
            || json!({ "host": host() }),
            &[],
        ),
        reads(
            "list_models",
            "The coding agents (harnesses) installed on a computer with their models and effort levels. Only needed when the user asks for a particular one.",
            || json!({ "host": host() }),
            &[],
        ),
        reads(
            "list_threads",
            "Threads, newest activity first, with their project, model and whether one is working now. Covers every computer unless host is given.",
            || {
                json!({
                    "host": host(),
                    "project": { "type": "string", "description": "Only this project, by name or id." },
                    "query": { "type": "string", "description": "Only threads whose title matches." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Per computer, default 20." },
                })
            },
            &[],
        ),
        reads(
            "search_threads",
            "Full-text search over everything said in threads, on every computer unless host is given.",
            || {
                json!({
                    "query": { "type": "string", "minLength": 1 },
                    "host": host(),
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Per computer, default 15." },
                })
            },
            &["query"],
        ),
        reads(
            "read_thread",
            "Reads a thread's newest items, or older ones by cursor. Long texts are cut unless whole=true.",
            || {
                json!({
                    "thread": thread(),
                    "cursor": { "type": "integer", "description": "The cursor the previous page named." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "whole": { "type": "boolean" },
                    "include_output": { "type": "boolean", "description": "Include tool output." },
                })
            },
            &["thread"],
        ),
        reads(
            "wait_for_thread",
            "Waits until a thread stops working and returns its last reply. If it is still working when the time is up, call it again.",
            || {
                json!({
                    "thread": thread(),
                    "seconds": { "type": "integer", "minimum": 0, "maximum": LONGEST_WAIT, "description": "Default 45." },
                })
            },
            &["thread"],
        ),
        reads(
            "recall",
            "The user's saved memories. Without names: an index. With names: their full text.",
            || {
                json!({
                    "names": { "type": "array", "items": { "type": "string" }, "maxItems": 20 },
                    "project": { "type": "string", "description": "Also include this project's memories, by name or id." },
                })
            },
            &[],
        ),
    ]
}

fn acting() -> Vec<Tool> {
    vec![
        acts(
            "create_thread",
            "Starts a coding agent on a task in one of the user's projects. It works in the project's folder and can change files and run commands. Returns a thread link right away; follow it with wait_for_thread.",
            || {
                json!({
                    "host": host(),
                    "project": { "type": "string", "description": "A project's name or id from list_projects." },
                    "prompt": { "type": "string", "minLength": 1, "description": "The task, with everything the agent needs to know. It can't see this conversation." },
                    "title": { "type": "string" },
                    "harness": { "type": "string", "enum": ["claude", "codex", "opencode", "antigravity"], "description": "Leave out for the user's default." },
                    "model": { "type": "string", "description": "A model's id or name from list_models. Leave out for the user's default." },
                    "effort": { "type": "string", "description": "An effort level from list_models." },
                })
            },
            &["project", "prompt"],
            false,
        ),
        acts(
            "message_thread",
            "Sends a message to a thread, continuing its work or steering it while it runs.",
            || json!({ "thread": thread(), "text": { "type": "string", "minLength": 1 } }),
            &["thread", "text"],
            false,
        ),
        acts(
            "cancel_thread",
            "Stops what a thread is doing. The thread stays and can be messaged again.",
            || json!({ "thread": thread() }),
            &["thread"],
            true,
        ),
    ]
}
