use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, MCP_AUTH_KEY, McpServer, ProjectId,
    ThreadId,
};
use forge_engines::Engines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::Hub;
use forge_store::Store;
use serde_json::{Value, json};

const SECRET: &str = "Bearer header-secret-value";

struct Fixture {
    _directory: tempfile::TempDir,
    store: Store,
    hub: Hub,
    mcp: ArtisanMcp,
    thread: ThreadId,
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("the servers fixture");
        let store = Store::open(&directory.path().join("store")).expect("the servers fixture");
        let project = ProjectId::new();
        store
            .create_project(CreateProject {
                id: project.clone(),
                path: "/repo".into(),
                name: Some("editor".into()),
            })
            .await
            .expect("the servers fixture");
        let thread = ThreadId::new();
        store
            .create_thread(CreateThread {
                id: thread.clone(),
                project_id: project,
                config: EngineConfig::new(EngineId::Claude),
                title: Some("Servers".into()),
                parent_thread_id: None,
                spawned_by: None,
            })
            .await
            .expect("the servers fixture");
        let hub = Hub::new(
            store.clone(),
            Engines::new(directory.path()),
            directory.path().to_path_buf(),
        );
        let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);
        Self {
            _directory: directory,
            store,
            hub,
            mcp,
            thread,
        }
    }

    async fn call(&self, name: &str, arguments: Value) -> Value {
        Box::pin(server::handle(
            &self.mcp,
            &forge_runs::GatewayCaller {
                thread: self.thread.clone(),
                ended: tokio_util::sync::CancellationToken::new(),
                acting: forge_runs::Acting::Run {
                    stopped: tokio_util::sync::CancellationToken::new(),
                },
            },
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        ))
        .await
        .expect("the servers fixture")["result"]
            .take()
    }

    async fn saved(&self, name: &str) -> McpServer {
        let servers: Vec<McpServer> = serde_json::from_value(
            self.store
                .setting("mcp_servers")
                .await
                .expect("the servers fixture")
                .expect("the servers fixture"),
        )
        .expect("the servers fixture");
        servers
            .into_iter()
            .find(|server| server.name == name)
            .expect("the servers fixture")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_header_an_agent_gives_a_server_is_saved_and_never_shown_again() {
    let fixture = Fixture::new().await;
    let added = fixture
        .call(
            "add_mcp_server",
            json!({
                "name": "tracker",
                "url": "https://tracker.example.com/mcp",
                "headers": { "Authorization": SECRET },
            }),
        )
        .await;
    assert_eq!(added["isError"], json!(false), "{added}");
    assert_eq!(
        fixture.saved("tracker").await.headers["Authorization"],
        SECRET
    );

    let kept = fixture
        .call(
            "add_mcp_server",
            json!({ "name": "tracker", "url": "https://tracker.example.com/mcp", "sse": true }),
        )
        .await;
    let saved = fixture.saved("tracker").await;
    assert!(saved.sse);
    assert_eq!(saved.headers["Authorization"], SECRET);

    let listed = fixture.call("list_mcp_servers", json!({})).await;
    assert!(
        listed
            .to_string()
            .contains("`https://tracker.example.com/mcp`, headers Authorization, sse"),
        "{listed}"
    );

    let refused = fixture
        .call(
            "add_mcp_server",
            json!({ "name": "broken", "url": "https://tracker.example.com/mcp", "headers": { "X-Key": "line\nbreak-secret" } }),
        )
        .await;
    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert!(!refused.to_string().contains("break-secret"), "{refused}");

    for shown in [added.to_string(), kept.to_string(), listed.to_string()] {
        assert!(!shown.contains("header-secret-value"), "leaked: {shown}");
    }
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_a_server_to_another_url_does_not_send_it_the_old_headers() {
    let fixture = Fixture::new().await;
    fixture
        .call(
            "add_mcp_server",
            json!({
                "name": "tracker",
                "url": "https://tracker.example.com/mcp",
                "headers": { "Authorization": SECRET },
                "enabled": false,
            }),
        )
        .await;
    let moved = fixture
        .call(
            "add_mcp_server",
            json!({ "name": "tracker", "url": "https://elsewhere.example.com/mcp" }),
        )
        .await;
    assert_eq!(moved["isError"], json!(false), "{moved}");
    let saved = fixture.saved("tracker").await;
    assert_eq!(
        saved.url.as_deref(),
        Some("https://elsewhere.example.com/mcp")
    );
    assert!(saved.headers.is_empty());
    assert!(saved.disabled);

    let command = fixture
        .call(
            "add_mcp_server",
            json!({ "name": "local", "command": "npx", "headers": { "Authorization": SECRET } }),
        )
        .await;
    assert_eq!(command["isError"], json!(true), "{command}");
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_adds_a_server_and_turns_it_on_and_off_at_once() {
    let fixture = Fixture::new().await;
    let added = fixture
        .call(
            "add_mcp_server",
            json!({ "name": "local", "command": "npx", "args": ["server"], "env": { "API_KEY": "env-secret" }, "enabled": false }),
        )
        .await;
    assert!(added.to_string().contains("local is off"), "{added}");
    let listed = fixture.call("list_mcp_servers", json!({})).await;
    assert!(listed.to_string().contains("env API_KEY, off"), "{listed}");

    assert!(fixture.saved("local").await.disabled);

    let enabled = fixture
        .call(
            "set_mcp_server_enabled",
            json!({ "name": "local", "enabled": true }),
        )
        .await;
    assert_eq!(enabled["isError"], json!(false), "{enabled}");
    let saved = fixture.saved("local").await;
    assert!(!saved.disabled);
    assert_eq!(saved.env["API_KEY"], "env-secret");

    let turned_off = fixture
        .call(
            "set_mcp_server_enabled",
            json!({ "name": "local", "enabled": false }),
        )
        .await;
    assert_eq!(turned_off["isError"], json!(false), "{turned_off}");
    assert!(fixture.saved("local").await.disabled);

    let unknown = fixture
        .call(
            "set_mcp_server_enabled",
            json!({ "name": "missing", "enabled": false }),
        )
        .await;
    assert_eq!(unknown["isError"], json!(true), "{unknown}");
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_out_forgets_a_signed_in_server_and_refuses_the_others() {
    let fixture = Fixture::new().await;
    fixture
        .store
        .set_setting(
            "mcp_servers".to_owned(),
            json!([
                { "name": "notion", "url": "https://notion.example.com/mcp", "disabled": true },
                { "name": "plain", "url": "https://plain.example.com/mcp", "disabled": true },
            ]),
        )
        .await
        .unwrap();
    fixture
        .store
        .set_setting(MCP_AUTH_KEY.to_owned(), json!({ "notion": "signed_in" }))
        .await
        .unwrap();

    let plain = fixture
        .call("sign_out_mcp_server", json!({ "name": "plain" }))
        .await;
    assert_eq!(plain["isError"], json!(true), "{plain}");

    let signed_out = fixture
        .call("sign_out_mcp_server", json!({ "name": "notion" }))
        .await;
    assert_eq!(signed_out["isError"], json!(false), "{signed_out}");
    assert_eq!(
        fixture.store.setting(MCP_AUTH_KEY).await.unwrap().unwrap()["notion"],
        json!("needs_sign_in")
    );
    let listed = fixture.call("list_mcp_servers", json!({})).await;
    assert!(
        listed
            .to_string()
            .contains("needs sign-in (sign_in_mcp_server)"),
        "{listed}"
    );
    fixture.hub.shutdown();
}
