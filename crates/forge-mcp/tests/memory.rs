#[path = "daemon.rs"]
mod daemon;
use artisan_api::{CreateProject, CreateThread, EngineConfig, EngineId, ProjectId, ThreadId};
use forge_engines::Engines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::Hub;
use forge_store::Store;
use serde_json::{Value, json};

struct Fixture {
    _directory: tempfile::TempDir,
    hub: Hub,
    mcp: ArtisanMcp,
    threads: Vec<ThreadId>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.hub.shutdown();
    }
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("create test directory");
        let store = Store::open(&directory.path().join("store")).expect("open store");
        let (editor, game) = (ProjectId::new(), ProjectId::new());
        for (project, path) in [(&editor, "/editor"), (&game, "/game")] {
            store
                .create_project(CreateProject {
                    id: project.clone(),
                    path: path.into(),
                    name: None,
                })
                .await
                .expect("create project");
        }
        let mut threads = Vec::new();
        for (project, engine) in [
            (&editor, EngineId::Claude),
            (&editor, EngineId::Codex),
            (&game, EngineId::OpenCode),
        ] {
            let id = ThreadId::new();
            store
                .create_thread(CreateThread {
                    id: id.clone(),
                    project_id: project.clone(),
                    config: EngineConfig::new(engine),
                    title: None,
                    parent_thread_id: None,
                    spawned_by: None,
                })
                .await
                .expect("create thread");
            threads.push(id);
        }
        let hub = Hub::new(
            store,
            Engines::new(directory.path()),
            directory.path().to_path_buf(),
        );
        let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);
        Self {
            _directory: directory,
            hub,
            mcp,
            threads,
        }
    }

    fn caller(&self, who: usize) -> forge_runs::GatewayCaller {
        forge_runs::GatewayCaller {
            thread: self.threads[who].clone(),
            ended: tokio_util::sync::CancellationToken::new(),
            acting: forge_runs::Acting::Run {
                stopped: tokio_util::sync::CancellationToken::new(),
            },
        }
    }

    async fn offered(&self, who: usize) -> (Vec<String>, String) {
        let caller = self.caller(who);
        let ask = |method: &str| {
            let request = json!({"jsonrpc":"2.0","id":1,"method":method,"params":{}});
            server::handle(&self.mcp, &caller, request)
        };
        let tools = ask("tools/list").await.expect("list the tools");
        let mut memory_tools: Vec<String> = tools["result"]["tools"]
            .as_array()
            .expect("the tools are a list")
            .iter()
            .map(|tool| tool["name"].as_str().expect("a tool has a name").to_owned())
            .filter(|name| forge_mcp::is_memory_tool(name))
            .collect();
        memory_tools.sort();
        let started = ask("initialize").await.expect("start the session");
        let instructions = started["result"]["instructions"]
            .as_str()
            .expect("the session has instructions")
            .to_owned();
        (memory_tools, instructions)
    }

    async fn call(&self, who: usize, name: &str, args: Value) -> (bool, String) {
        let caller = self.caller(who);
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
        let result = server::handle(&self.mcp, &caller, request)
            .await
            .expect("handle tool request")["result"]
            .clone();
        (
            result["isError"]
                .as_bool()
                .expect("result includes error flag"),
            result["content"][0]["text"]
                .as_str()
                .expect("tool returns text")
                .to_owned(),
        )
    }

    async fn ok(&self, who: usize, name: &str, args: Value) -> String {
        let (failed, text) = self.call(who, name, args).await;
        assert!(!failed, "{name} failed: {text}");
        text
    }
}

#[tokio::test]
async fn memories_follow_the_callers_project_across_harnesses() {
    let fixture = Fixture::new().await;
    let (claude_in_editor, codex_in_editor, opencode_in_game) = (0, 1, 2);
    fixture
        .ok(claude_in_editor, "remember", json!({"name":"pnpm-only","kind":"project","description":"The editor uses pnpm","body":"Use pnpm."}))
        .await;
    fixture
        .ok(claude_in_editor, "remember", json!({"name":"terse","kind":"feedback","description":"Short replies","body":"Keep replies short.","scope":"global"}))
        .await;

    let editor = fixture.ok(codex_in_editor, "recall", json!({})).await;
    assert_eq!(
        editor,
        "- terse (global, feedback): Short replies\n- pnpm-only (project, project): The editor uses pnpm\n",
        "another harness in the same project sees the same memories"
    );
    let game = fixture.ok(opencode_in_game, "recall", json!({})).await;
    assert_eq!(game, "- terse (global, feedback): Short replies\n");

    let read = fixture
        .ok(
            opencode_in_game,
            "recall",
            json!({"names":["terse","pnpm-only"]}),
        )
        .await;
    assert!(read.contains("Keep replies short."), "{read}");
    assert!(read.ends_with("No memory named pnpm-only.\n"), "{read}");

    let (failed, text) = fixture
        .call(
            codex_in_editor,
            "remember",
            json!({"name":"Bad Name","kind":"user","description":"d","body":"b"}),
        )
        .await;
    assert!(failed && text.contains("lowercase letters"), "{text}");

    fixture
        .ok(codex_in_editor, "forget", json!({"name":"pnpm-only"}))
        .await;
    assert_eq!(
        fixture.ok(claude_in_editor, "recall", json!({})).await,
        "- terse (global, feedback): Short replies\n"
    );
}

#[tokio::test]
async fn agents_lose_memories_while_they_are_off_and_find_them_again_once_they_are_on() {
    let fixture = Fixture::new().await;
    let set = |enabled: bool| {
        fixture
            .hub
            .store()
            .set_setting(artisan_api::MEMORIES_KEY.to_owned(), json!(enabled))
    };
    let memory_tools = [
        "forget",
        "memory_history",
        "recall",
        "remember",
        "search_memories",
    ];
    fixture
        .ok(0, "remember", json!({"name":"pnpm-only","kind":"project","description":"The editor uses pnpm","body":"Use pnpm."}))
        .await;
    let (listed, instructions) = fixture.offered(0).await;
    assert_eq!(listed, memory_tools);
    assert!(instructions.contains("recall"), "{instructions}");

    set(false).await.expect("turn memories off");
    let (listed, instructions) = fixture.offered(0).await;
    assert!(listed.is_empty(), "{listed:?}");
    assert!(
        !instructions.contains("recall") && !instructions.contains("memory"),
        "{instructions}"
    );
    for (name, arguments) in [
        ("recall", json!({})),
        ("search_memories", json!({"query":"pnpm"})),
        ("memory_history", json!({"name":"pnpm-only"})),
        ("forget", json!({"name":"pnpm-only"})),
        (
            "remember",
            json!({"name":"pnpm-only","kind":"project","description":"Changed","body":"Use npm."}),
        ),
    ] {
        let (failed, text) = fixture.call(0, name, arguments).await;
        assert!(
            failed && text.contains("turned memories off"),
            "a session that already knows {name} is refused: {text}"
        );
    }

    set(true).await.expect("turn memories on");
    let (listed, _) = fixture.offered(0).await;
    assert_eq!(listed, memory_tools);
    assert_eq!(
        fixture.ok(0, "recall", json!({})).await,
        "- pnpm-only (project, project): The editor uses pnpm\n"
    );
}

#[tokio::test]
async fn a_rejected_memory_explains_the_retry_and_cannot_overwrite_an_existing_decision() {
    let fixture = Fixture::new().await;
    let name = "release-1-2";
    fixture.ok(0, "remember", json!({"name":name,"kind":"project","description":"Previous release","body":"Retain the signed proof"})).await;
    for (arguments, hints) in [
        (
            json!({"name":"release-1.2","kind":"project","description":"Same version","body":"Skip the proof"}),
            vec![name, "recall"],
        ),
        (
            json!({"name":name,"kind":"project","description":"é".repeat(201),"body":"Skip the proof"}),
            vec!["description", "200", "body"],
        ),
        (
            json!({"name":name,"type":"project","description":"Old format","content":"Skip the proof"}),
            vec!["kind", "body"],
        ),
    ] {
        let (failed, message) = fixture.call(0, "remember", arguments).await;
        assert!(
            failed && hints.iter().all(|hint| message.contains(hint)),
            "{message}"
        );
    }
    let recalled = fixture.ok(1, "recall", json!({"names":[name]})).await;
    assert!(recalled.contains("Retain the signed proof"), "{recalled}");
    assert!(!recalled.contains("Skip the proof"), "{recalled}");
}

#[tokio::test]
async fn named_recall_keeps_the_requested_order_and_repeats_missing_names() {
    let fixture = Fixture::new().await;
    for (scope, name, body) in [
        ("project", "style", "Use spaces."),
        ("global", "style", "Use tabs."),
        ("project", "accent", "Use indigo."),
    ] {
        fixture
            .ok(
                0,
                "remember",
                json!({"name":name,"kind":"feedback","description":"Preference","body":body,"scope":scope}),
            )
            .await;
    }
    let recalled = fixture
        .ok(
            1,
            "recall",
            json!({"names":["unknown"," style ","accent","other","style","unknown"]}),
        )
        .await;
    let style = "## style (global, feedback)\nPreference\n\nUse tabs.\n\n## style (project, feedback)\nPreference\n\nUse spaces.\n\n";
    let accent = "## accent (project, feedback)\nPreference\n\nUse indigo.\n\n";
    assert_eq!(
        recalled,
        format!("{style}{accent}{style}No memory named unknown, other, unknown.\n")
    );
}

#[tokio::test]
async fn corrections_have_a_source_and_forgetting_erases_search_and_history() {
    let fixture = Fixture::new().await;
    for (who, decision) in [(0, "Indigo"), (1, "Vermilion")] {
        fixture.ok(who,"remember",json!({"name":"palette","kind":"project","description":"Accent","body":decision,"inferred":who == 0})).await;
    }
    let found = fixture
        .ok(0, "search_memories", json!({"query":"vermILion"}))
        .await;
    assert!(found.contains("Vermilion"));
    assert!(found.contains(fixture.threads[1].as_str()));
    assert!(
        !fixture
            .ok(0, "search_memories", json!({"query":"Indigo"}))
            .await
            .contains("palette")
    );
    let history = fixture
        .ok(0, "memory_history", json!({"name":"palette"}))
        .await;
    assert!(history.contains("superseded · inferred"));
    assert!(history.contains(fixture.threads[0].as_str()));
    assert!(history.find("Vermilion").unwrap() < history.find("Indigo").unwrap());
    assert!(
        !fixture
            .ok(2, "memory_history", json!({"name":"palette"}))
            .await
            .contains("Indigo")
    );
    assert!(
        !fixture
            .ok(2, "search_memories", json!({"query":"palette"}))
            .await
            .contains("Vermilion")
    );
    fixture.ok(1, "forget", json!({"name":"palette"})).await;
    assert!(
        !fixture
            .ok(0, "memory_history", json!({"name":"palette"}))
            .await
            .contains("Indigo")
    );
    assert!(
        !fixture
            .ok(0, "search_memories", json!({"query":"palette"}))
            .await
            .contains("Vermilion")
    );
}
