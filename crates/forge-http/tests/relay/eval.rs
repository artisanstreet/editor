use super::{DESKTOP, MACHINE, TwoMachines, WAIT, app_in, linked_machines, linked_project};
use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, Phase, ProjectId,
    Status, ThreadId, ToolKind,
};
use forge_engines::Launch;
use forge_mcp::ToolSet as _;
use forge_store::NewItem;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

#[path = "eval/browser.rs"]
mod browser;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    engine: EngineId,
    root: String,
    threads: Vec<Conversation>,
    cases: Vec<Vec<Call>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Conversation {
    project: Project,
    id: ThreadId,
    title: String,
    items: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Project {
    Current,
    Other,
    Peer,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Entry {
    Message {
        id: ItemId,
        text: String,
        padding: usize,
    },
    Read {
        id: ItemId,
        path: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    name: String,
    arguments: Value,
    browser: Option<browser::Reply>,
    #[serde(default)]
    phase: PhaseOfRun,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PhaseOfRun {
    #[default]
    Live,
    Between,
    Stopped,
}

async fn seed(machines: &TwoMachines, engine: EngineId, threads: &[Conversation]) {
    let local = machines.desktop.hub.store();
    let caller = local.thread(&machines.caller).await.unwrap().unwrap();
    let current = local.project(&caller.project_id).await.unwrap().unwrap();
    let peer = machines.mini.hub.store();
    let remote = peer.project(&machines.mini_project).await.unwrap().unwrap();
    let other = local
        .create_project(CreateProject {
            id: ProjectId::from("site"),
            name: Some("Site".into()),
            path: "/workspace/site".into(),
        })
        .await
        .unwrap();
    for thread in threads {
        let (store, project) = match thread.project {
            Project::Current => (local, &current),
            Project::Other => (local, &other),
            Project::Peer => (peer, &remote),
        };
        store
            .create_thread(CreateThread {
                id: thread.id.clone(),
                project_id: project.id.clone(),
                config: EngineConfig::new(engine),
                title: Some(thread.title.clone()),
                parent_thread_id: None,
                spawned_by: None,
            })
            .await
            .unwrap();
        for entry in &thread.items {
            let (id, kind) = match entry {
                Entry::Message { id, text, padding } => (
                    id,
                    ItemKind::AssistantMessage {
                        text: format!("{}{text}", "x".repeat(*padding)).into(),
                        phase: Phase::Final,
                    },
                ),
                Entry::Read { id, path } => (
                    id,
                    ItemKind::Tool {
                        tool: ToolKind::Read {
                            path: format!("{}/{path}", project.path),
                            range: None,
                        },
                        title: None,
                        output: None,
                        exit_code: None,
                        approval: None,
                    },
                ),
            };
            store
                .upsert_item(NewItem {
                    id: id.clone(),
                    thread_id: thread.id.clone(),
                    run_id: None,
                    parent_id: None,
                    native_id: None,
                    status: Status::Done,
                    kind,
                })
                .await
                .unwrap();
        }
    }
}

fn gateway(thread: &ThreadId) -> forge_runs::GatewayCaller {
    forge_runs::GatewayCaller {
        thread: thread.clone(),
        ended: CancellationToken::new(),
        acting: forge_runs::Acting::Run {
            stopped: CancellationToken::new(),
        },
    }
}

async fn schemas(machines: &TwoMachines, set: &impl forge_mcp::ToolSet) -> Value {
    let response = forge_mcp::server::handle(
        set,
        &gateway(&machines.caller),
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await
    .unwrap();
    response["result"]["tools"].clone()
}

async fn catalog(machines: &TwoMachines, engine: EngineId) -> Value {
    let mut launch = Launch::default();
    forge_engines::with_gateway_mcp(engine, &mut launch, "artisan", "http://127.0.0.1/");
    let browser = browser::tools(&machines.desktop);
    json!({
        "tools": schemas(machines, &machines.mcp).await,
        "instructions": machines.mcp.instructions(),
        "browser": {"tools":schemas(machines, &browser).await,"instructions":browser.instructions()},
        "timeout": launch.env.iter().find(|(key,_)| key == "MCP_TOOL_TIMEOUT").map(|(_,value)| value),
        "desktop": DESKTOP,
        "peer": MACHINE,
    })
}

async fn replay(machines: &TwoMachines, calls: Vec<Call>) -> Vec<Value> {
    let mut results = Vec::new();
    for call in calls {
        if let Some(reply) = call.browser {
            results.push(
                tokio::time::timeout(WAIT, browser::call(call.name, call.arguments, reply))
                    .await
                    .expect("the extension fixture must answer within the relay test timeout"),
            );
            continue;
        }
        let available = matches!(
            artisan_api::canonical_tool_name(&call.name),
            "recall"
                | "remember"
                | "search_memories"
                | "read_thread"
                | "read_thread_item"
                | "search_threads"
                | "grep_threads"
                | "list_threads"
                | "find_threads_touching_files"
                | "list_hosts"
                | "list_projects"
                | "get_thread"
                | "list_agents"
        );
        let retired = matches!(call.name.as_str(), "thread_send" | "publish_work")
            && !machines
                .mcp
                .tools()
                .iter()
                .any(|tool| tool.name == machines.mcp.canonical_name(&call.name));
        if available || retired {
            let mut caller = gateway(&machines.caller);
            match call.phase {
                PhaseOfRun::Live => {}
                PhaseOfRun::Between => caller.acting = forge_runs::Acting::Between,
                PhaseOfRun::Stopped => caller.ended.cancel(),
            }
            let result = forge_mcp::server::handle(
                &machines.mcp,
                &caller,
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":call.name,"arguments":call.arguments}}),
            );
            results.push(
                tokio::time::timeout(WAIT, result)
                    .await
                    .expect("fixture tool must finish within the relay test timeout")
                    .unwrap(),
            );
        } else {
            results.push(json!({"error":{"message":"Tool unavailable in this fixture"}}));
        }
    }
    results
}

#[tokio::test]
async fn a_simulated_browser_timeout_preserves_the_deadline_for_the_next_peer_read() {
    let desktop = tempfile::tempdir().unwrap();
    let peer = tempfile::tempdir().unwrap();
    let machines = linked_machines(
        app_in(desktop.path().into()),
        app_in(peer.path().into()),
        EngineId::Claude,
        ThreadId::from("caller"),
    )
    .await;
    seed(
        &machines,
        EngineId::Claude,
        &[Conversation {
            project: Project::Peer,
            id: ThreadId::from("proof"),
            title: "Review".into(),
            items: vec![Entry::Message {
                id: ItemId::from("code"),
                text: "Order 814".into(),
                padding: 0,
            }],
        }],
    )
    .await;
    let calls = vec![
        Call {
            name: "screenshot".into(),
            arguments: json!({"tab":"t52"}),
            browser: Some(browser::Reply::NoAnswer),
            phase: PhaseOfRun::Live,
        },
        Call {
            name: "read_thread_item".into(),
            arguments: json!({"item":"code", "thread":format!("artisan://thread/{MACHINE}/proof")}),
            browser: None,
            phase: PhaseOfRun::Live,
        },
    ];
    let results = tokio::time::timeout(WAIT, replay(&machines, calls))
        .await
        .expect("the screenshot uses a separate clock");
    assert_eq!(results[0]["result"]["isError"], true);
    assert!(
        results[1]["result"]["structuredContent"]["text"]
            .as_str()
            .unwrap()
            .contains("Order 814")
    );
}

#[tokio::test]
async fn a_continuation_reads_and_resumes_on_the_linked_machine() {
    let desktop = tempfile::tempdir().unwrap();
    let peer = tempfile::tempdir().unwrap();
    let machines = linked_machines(
        app_in(desktop.path().into()),
        app_in(peer.path().into()),
        EngineId::Claude,
        ThreadId::from("caller"),
    )
    .await;
    let conversation = |project, text: &str| Conversation {
        project,
        id: ThreadId::from("copy"),
        title: "Review".into(),
        items: vec![Entry::Message {
            id: ItemId::from("log"),
            text: text.to_owned(),
            padding: 4500,
        }],
    };
    seed(
        &machines,
        EngineId::Claude,
        &[
            conversation(Project::Current, "local"),
            conversation(Project::Peer, "blått"),
        ],
    )
    .await;
    let link = format!("artisan://thread/{MACHINE}/copy");
    let here = format!("artisan://thread/{DESKTOP}/copy");
    let request = |thread: &str, offset, limit| Call {
        name: "read_thread_item".into(),
        arguments: json!({"thread":thread, "item":"log", "offset":offset, "limit":limit}),
        browser: None,
        phase: PhaseOfRun::Live,
    };
    let pages = replay(
        &machines,
        vec![
            request(&link, 4000, 16000),
            request(&here, 4000, 16000),
            request(
                &format!("artisan://thread/{MACHINE}/unrelated"),
                4000,
                16000,
            ),
        ],
    )
    .await;
    let remote = &pages[0]["result"]["structuredContent"];
    assert_eq!(remote["thread"], link, "{pages:?}");
    let text = remote["text"].as_str().unwrap();
    let start = 4000 + text.find('å').unwrap();
    assert!(!text.contains("local"));
    assert!(
        pages[1]["result"]["structuredContent"]["text"]
            .as_str()
            .unwrap()
            .contains("local")
    );
    assert_eq!(pages[2]["result"]["isError"], true);
    assert!(!pages[2].to_string().contains("blått"));
    let next = replay(
        &machines,
        vec![
            request(remote["thread"].as_str().unwrap(), start, 2),
            request(&link, start + 1, 2),
        ],
    )
    .await;
    let chunk = &next[0]["result"]["structuredContent"];
    assert_eq!(chunk["text"], "å");
    assert_eq!(chunk["next_offset"], start + 2);
    assert_eq!(chunk["total_bytes"], remote["total_bytes"]);
    assert_eq!(next[1]["result"]["isError"], true);
    let end = replay(&machines, vec![request(&link, start + 2, 100)]).await;
    let last = &end[0]["result"]["structuredContent"];
    assert!(last["text"].as_str().unwrap().starts_with("tt"));
    assert!(last["next_offset"].is_null());
}

#[tokio::test]
async fn a_clipped_peer_output_gives_the_exact_first_omitted_byte_in_that_item() {
    let desktop = tempfile::tempdir().unwrap();
    let peer = tempfile::tempdir().unwrap();
    let machines = linked_machines(
        app_in(desktop.path().into()),
        app_in(peer.path().into()),
        EngineId::Claude,
        ThreadId::from("caller"),
    )
    .await;
    let thread = ThreadId::from("result");
    seed(
        &machines,
        EngineId::Claude,
        &[Conversation {
            project: Project::Peer,
            id: thread.clone(),
            title: "Proof".into(),
            items: vec![Entry::Message {
                id: ItemId::from("before"),
                text: "Read the proof".into(),
                padding: 0,
            }],
        }],
    )
    .await;
    let tail = "🚀 finished";
    machines
        .mini
        .hub
        .store()
        .upsert_item(NewItem {
            id: ItemId::from("printed"),
            thread_id: thread,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::Tool {
                tool: ToolKind::Shell {
                    command: "print blått".into(),
                    cwd: None,
                    background: false,
                    watch: false,
                },
                title: None,
                output: Some(artisan_api::Output::from_text(&format!(
                    "{}{tail}",
                    "o".repeat(3999)
                ))),
                exit_code: Some(0),
                approval: None,
            },
        })
        .await
        .unwrap();
    let link = format!("artisan://thread/{MACHINE}/result");
    let call = |name: &str, arguments| Call {
        name: name.into(),
        arguments,
        browser: None,
        phase: PhaseOfRun::Live,
    };
    let pages = replay(
        &machines,
        vec![
            call("read_thread", json!({"thread":link})),
            call("read_thread", json!({"thread":link,"include_output":true})),
        ],
    )
    .await;
    assert!(!pages[0].to_string().contains("oooo"));
    let excerpt = pages[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!excerpt.contains(tail));
    let offset: u64 = excerpt
        .split_once("offset=")
        .unwrap()
        .1
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let next = replay(
        &machines,
        vec![call(
            "read_thread_item",
            json!({
                "thread":link,"item":"printed","offset":offset,"include_output":true
            }),
        )],
    )
    .await;
    assert_eq!(
        next[0]["result"]["structuredContent"]["text"]
            .as_str()
            .unwrap()
            .trim_end(),
        tail
    );
}

#[tokio::test]
#[ignore = "python3 -m src.eval supplies the isolated scenarios"]
async fn tooling() {
    let directory = PathBuf::from(std::env::var_os("ARTISAN_EVAL_DIR").unwrap());
    let batch: Batch =
        serde_json::from_slice(&std::fs::read(directory.join("requests.json")).unwrap()).unwrap();
    let desktop = tempfile::tempdir().unwrap();
    let peer = tempfile::tempdir().unwrap();
    let machines = linked_project(
        app_in(desktop.path().into()),
        app_in(peer.path().into()),
        batch.engine,
        ThreadId::from("caller"),
        &batch.root,
    )
    .await;
    let environment = catalog(&machines, batch.engine).await;
    if batch
        .cases
        .iter()
        .flatten()
        .any(|call| call.browser.is_none())
    {
        seed(&machines, batch.engine, &batch.threads).await;
    }
    let mut results = Vec::new();
    for case in batch.cases {
        if !case.iter().any(|call| call.name == "remember") {
            results.push(replay(&machines, case).await);
            continue;
        }
        let desktop = tempfile::tempdir().unwrap();
        let peer = tempfile::tempdir().unwrap();
        let machines = linked_project(
            app_in(desktop.path().into()),
            app_in(peer.path().into()),
            batch.engine,
            ThreadId::from("caller"),
            &batch.root,
        )
        .await;
        seed(&machines, batch.engine, &batch.threads).await;
        results.push(replay(&machines, case).await);
    }
    let report = json!({"environment":environment, "results":results});
    std::fs::write(
        directory.join("responses.json"),
        serde_json::to_vec(&report).unwrap(),
    )
    .unwrap();
}
