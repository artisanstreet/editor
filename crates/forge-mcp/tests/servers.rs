use artisan_api::{
    CreateProject, CreateThread, Decision, EngineConfig, EngineId, MCP_AUTH_KEY, McpServer,
    ProjectId, ThreadId,
};
use forge_engines::Engines;
use forge_mcp::{ArtisanMcp, server};
use forge_runs::Hub;
use forge_store::Store;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

    async fn call_answering(
        &self,
        name: &'static str,
        arguments: Value,
        decision: Decision,
    ) -> (Value, String) {
        Box::pin(async { tokio::join!(self.call(name, arguments), self.answer(decision)) }).await
    }

    async fn answer(&self, decision: Decision) -> String {
        let pending = Arc::new(Mutex::new(None));
        test_support::wait::eventually("approval card to appear", Duration::from_secs(10), || {
            let store = self.store.clone();
            let pending = Arc::clone(&pending);
            async move {
                let found = store
                    .items_awaiting_user()
                    .await
                    .expect("the servers fixture")
                    .into_iter()
                    .next()
                    .map(|item| item.id);
                let present = found.is_some();
                *pending.lock().expect("the servers fixture") = found;
                present
            }
        })
        .await;
        let id = pending
            .lock()
            .expect("the servers fixture")
            .take()
            .expect("the servers fixture");
        let card = serde_json::to_string(
            &self
                .store
                .item(&id)
                .await
                .expect("the servers fixture")
                .expect("the servers fixture"),
        )
        .expect("the servers fixture");
        self.hub
            .answer(&id, artisan_api::Answer::Approval { decision })
            .await
            .expect("the servers fixture");
        card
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
    let (added, card) = fixture
        .call_answering(
            "add_mcp_server",
            json!({
                "name": "tracker",
                "url": "https://tracker.example.com/mcp",
                "headers": { "Authorization": SECRET },
            }),
            Decision::AllowOnce,
        )
        .await;
    assert_eq!(added["isError"], json!(false), "{added}");
    assert!(card.contains("sending the headers Authorization"), "{card}");
    assert_eq!(
        fixture.saved("tracker").await.headers["Authorization"],
        SECRET
    );

    let (kept, second_card) = fixture
        .call_answering(
            "add_mcp_server",
            json!({ "name": "tracker", "url": "https://tracker.example.com/mcp", "sse": true }),
            Decision::AllowOnce,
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

    for shown in [
        added.to_string(),
        card,
        kept.to_string(),
        second_card,
        listed.to_string(),
    ] {
        assert!(!shown.contains("header-secret-value"), "leaked: {shown}");
    }
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_a_server_to_another_url_does_not_send_it_the_old_headers() {
    let fixture = Fixture::new().await;
    fixture
        .call_answering(
            "add_mcp_server",
            json!({
                "name": "tracker",
                "url": "https://tracker.example.com/mcp",
                "headers": { "Authorization": SECRET },
                "enabled": false,
            }),
            Decision::AllowOnce,
        )
        .await;
    let (moved, _) = fixture
        .call_answering(
            "add_mcp_server",
            json!({ "name": "tracker", "url": "https://elsewhere.example.com/mcp" }),
            Decision::AllowOnce,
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
async fn a_server_is_turned_on_or_off_only_when_the_user_agrees() {
    let fixture = Fixture::new().await;
    let (added, card) = fixture
        .call_answering(
            "add_mcp_server",
            json!({ "name": "local", "command": "npx", "args": ["server"], "env": { "API_KEY": "env-secret" }, "enabled": false }),
            Decision::AllowOnce,
        )
        .await;
    assert!(card.contains("turned off"), "{card}");
    assert!(added.to_string().contains("local is off"), "{added}");
    let listed = fixture.call("list_mcp_servers", json!({})).await;
    assert!(listed.to_string().contains("env API_KEY, off"), "{listed}");

    let (declined, _) = fixture
        .call_answering(
            "set_mcp_server_enabled",
            json!({ "name": "local", "enabled": true }),
            Decision::DenyOnce,
        )
        .await;
    assert_eq!(declined["isError"], json!(true), "{declined}");
    assert!(fixture.saved("local").await.disabled);

    let (enabled, _) = fixture
        .call_answering(
            "set_mcp_server_enabled",
            json!({ "name": "local", "enabled": true }),
            Decision::AllowOnce,
        )
        .await;
    assert_eq!(enabled["isError"], json!(false), "{enabled}");
    let saved = fixture.saved("local").await;
    assert!(!saved.disabled);
    assert_eq!(saved.env["API_KEY"], "env-secret");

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

    let (declined, _) = fixture
        .call_answering(
            "sign_out_mcp_server",
            json!({ "name": "notion" }),
            Decision::DenyOnce,
        )
        .await;
    assert_eq!(declined["isError"], json!(true), "{declined}");
    assert_eq!(
        fixture.store.setting(MCP_AUTH_KEY).await.unwrap().unwrap()["notion"],
        json!("signed_in")
    );

    let (signed_out, _) = fixture
        .call_answering(
            "sign_out_mcp_server",
            json!({ "name": "notion" }),
            Decision::AllowOnce,
        )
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
