use artisan_api::{CreateProject, CreateThread, EngineConfig, EngineId, ProjectId, ThreadId};
use axum::Router;
use axum::extract::Query;
use axum::routing::get;
use forge_engines::{Engines, Marketplace};
use forge_mcp::{ArtisanMcp, server};
use forge_runs::Hub;
use forge_store::Store;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use test_support::http::StubServer;

struct Session {
    hub: Hub,
    store: Store,
    mcp: ArtisanMcp,
    thread: ThreadId,
}

async fn session(data: &Path, marketplace: Marketplace) -> Session {
    let store = Store::open(&data.join("store")).expect("the test fixture is set up");
    let project = ProjectId::new();
    store
        .create_project(CreateProject {
            id: project.clone(),
            path: "/repo".into(),
            name: Some("editor".into()),
        })
        .await
        .expect("the test fixture is set up");
    let thread = ThreadId::new();
    store
        .create_thread(CreateThread {
            id: thread.clone(),
            project_id: project,
            config: EngineConfig::new(EngineId::Claude),
            title: Some("Skills".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .expect("the test fixture is set up");
    let hub = Hub::new(
        store.clone(),
        Engines::with_marketplace(data, marketplace),
        data.to_path_buf(),
    );
    let mcp = ArtisanMcp::new(hub.clone(), forge_mcp::machines::Machines::Unenrolled);
    Session {
        hub,
        store,
        mcp,
        thread,
    }
}

impl Session {
    fn start(&self, name: &'static str, arguments: Value) -> tokio::task::JoinHandle<Value> {
        let mcp = self.mcp.clone();
        let thread = self.thread.clone();
        tokio::spawn(async move {
            server::handle(
                &mcp,
                &forge_runs::GatewayCaller {
                    thread,
                    ended: tokio_util::sync::CancellationToken::new(),
                    acting: forge_runs::Acting::Run {
                        stopped: tokio_util::sync::CancellationToken::new(),
                    },
                },
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
            )
            .await
            .expect("a tool call is answered")
        })
    }

    async fn call(&self, name: &'static str, arguments: Value) -> Value {
        self.start(name, arguments)
            .await
            .expect("the test fixture is set up")
    }

    async fn call_and_decide(
        &self,
        name: &'static str,
        arguments: Value,
        decision: artisan_api::Decision,
    ) -> Value {
        let calling = self.start(name, arguments);
        let asked = self.decide_next_approval(decision).await;
        let reply = calling.await.expect("the test fixture is set up");
        assert!(!asked.is_empty(), "{name} asked the user: {reply}");
        reply
    }

    async fn decide_next_approval(&self, decision: artisan_api::Decision) -> String {
        let pending = std::sync::Arc::new(std::sync::Mutex::new(None));
        test_support::wait::eventually("approval card to appear", Duration::from_secs(10), || {
            let store = self.store.clone();
            let pending = std::sync::Arc::clone(&pending);
            async move {
                let found = store
                    .items_awaiting_user()
                    .await
                    .expect("read awaiting items")
                    .into_iter()
                    .next()
                    .map(|item| item.id);
                let present = found.is_some();
                *pending.lock().expect("pending lock") = found;
                present
            }
        })
        .await;
        let item = pending
            .lock()
            .expect("pending lock")
            .take()
            .expect("pending approval id");
        let asked = serde_json::to_string(
            &self
                .store
                .item(&item)
                .await
                .expect("read the approval")
                .expect("the approval exists"),
        )
        .expect("an item serializes");
        self.hub
            .answer(&item, artisan_api::Answer::Approval { decision })
            .await
            .expect("answer approval");
        asked
    }
}

fn text(reply: &Value) -> String {
    reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text result: {reply}"))
        .to_owned()
}

fn failed(reply: &Value) -> bool {
    reply["result"]["isError"] == json!(true)
}

fn repository_archive() -> Vec<u8> {
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (path, body) in [
        (
            "skills-main/skills/pdf/SKILL.md",
            "---\nname: pdf\ndescription: Fills PDF forms.\n---\n\nFill them.\n",
        ),
        ("skills-main/skills/pdf/forms.md", "Every field.\n"),
        (
            "skills-main/skills/other/SKILL.md",
            "---\nname: other\ndescription: Something else.\n---\n",
        ),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive
            .append_data(&mut header, path, body.as_bytes())
            .expect("the test fixture is set up");
    }
    archive
        .into_inner()
        .expect("the test fixture is set up")
        .finish()
        .expect("the test fixture is set up")
}

async fn marketplace_stub() -> StubServer {
    StubServer::serve(
        Router::new()
            .route(
                "/api/search",
                get(|Query(query): Query<HashMap<String, String>>| async move {
                    let skills = if query.get("q").map(String::as_str) == Some("pdf") {
                        json!([
                            {"source": "acme/skills", "skillId": "pdf", "name": "pdf", "installs": 12500},
                            {"source": "small/tools", "skillId": "pdf", "name": "pdf", "installs": 40},
                        ])
                    } else {
                        json!([])
                    };
                    axum::Json(json!({ "skills": skills }))
                }),
            )
            .route(
                "/acme/skills/tar.gz/HEAD",
                get(|| async { repository_archive() }),
            ),
    )
    .await
}

fn stubbed(stub: &StubServer) -> Marketplace {
    Marketplace {
        search: stub.url().to_owned(),
        archives: stub.url().to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skill_found_by_searching_the_marketplace_installs_once_the_user_approves() {
    let directory = tempfile::tempdir().unwrap();
    let stub = marketplace_stub().await;
    let session = session(directory.path(), stubbed(&stub)).await;

    let found = text(
        &session
            .call("search_marketplace", json!({"query": "pdf"}))
            .await,
    );
    assert_eq!(
        found,
        "- **pdf** by acme/skills, 12500 installs, 1 other publisher `skills.sh:acme/skills/pdf`"
    );
    assert_eq!(
        text(
            &session
                .call("search_marketplace", json!({"query": "nothing"}))
                .await
        ),
        "No skills match."
    );

    let declined = session
        .call_and_decide(
            "install_marketplace_skill",
            json!({"id": "skills.sh:acme/skills/pdf"}),
            artisan_api::Decision::DenyOnce,
        )
        .await;
    assert!(failed(&declined), "{declined}");
    assert!(
        !text(&session.call("list_skills", json!({})).await).contains("pdf"),
        "a declined install adds nothing"
    );

    let installed = session
        .call_and_decide(
            "install_marketplace_skill",
            json!({"id": "skills.sh:acme/skills/pdf"}),
            artisan_api::Decision::AllowOnce,
        )
        .await;
    assert!(!failed(&installed), "{installed}");
    assert!(
        text(&installed).contains("**pdf** `local.pdf`"),
        "{installed}"
    );
    let listed = text(&session.call("list_skills", json!({})).await);
    assert!(listed.contains("`local.pdf`"), "{listed}");
    assert!(listed.contains("Fills PDF forms."), "{listed}");
    assert!(!listed.contains("other"), "only the chosen skill: {listed}");

    let missing = session
        .call_and_decide(
            "install_marketplace_skill",
            json!({"id": "skills.sh:acme/skills/absent"}),
            artisan_api::Decision::AllowOnce,
        )
        .await;
    assert!(failed(&missing), "{missing}");
    assert!(
        text(&missing).contains("acme/skills has no skill named absent"),
        "{missing}"
    );
    session.hub.shutdown();
}

fn install_fake_claude(data: &Path) {
    let engine_dir = data.join("engines").join(EngineId::Claude.to_string());
    let entry = engine_dir
        .join("versions/1.0.0")
        .join(forge_engines::host_entry(EngineId::Claude).expect("the test fixture is set up"));
    std::fs::create_dir_all(entry.parent().expect("the test fixture is set up"))
        .expect("the test fixture is set up");
    std::fs::write(entry, "").expect("the test fixture is set up");
    std::fs::write(engine_dir.join("current"), "1.0.0").expect("the test fixture is set up");
}

fn write_skill(dir: &Path, name: &str, description: &str) {
    std::fs::create_dir_all(dir.join(name)).expect("the test fixture is set up");
    std::fs::write(
        dir.join(name).join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n\nDo it well.\n"),
    )
    .expect("the test fixture is set up");
}

fn found_id(listed: &str, name: &str) -> String {
    let line = listed
        .lines()
        .find(|line| line.contains(&format!("**{name}**")))
        .unwrap_or_else(|| panic!("{name} is listed: {listed}"));
    assert!(line.contains("found in a harness"), "{line}");
    line.split('`')
        .nth(1)
        .unwrap_or_else(|| panic!("{name} has an id: {line}"))
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn skills_found_in_a_harness_are_adopted_or_deleted_only_with_the_users_approval() {
    let directory = tempfile::tempdir().unwrap();
    install_fake_claude(directory.path());
    let session = session(directory.path(), Marketplace::default()).await;
    let claude_skills = session
        .hub
        .engines()
        .home(EngineId::Claude)
        .join(".claude/skills");
    write_skill(&claude_skills, "pdf", "Fills PDF forms.");
    write_skill(&claude_skills, "scratch", "Left behind.");

    let listed = text(&session.call("list_skills", json!({})).await);
    let pdf = found_id(&listed, "pdf");
    let scratch = found_id(&listed, "scratch");

    let declined = session
        .call_and_decide(
            "discard_skill",
            json!({"id": scratch}),
            artisan_api::Decision::DenyOnce,
        )
        .await;
    assert!(failed(&declined), "{declined}");
    assert!(
        claude_skills.join("scratch/SKILL.md").is_file(),
        "a declined delete keeps the skill"
    );

    let discarded = session
        .call_and_decide(
            "discard_skill",
            json!({"id": scratch}),
            artisan_api::Decision::AllowOnce,
        )
        .await;
    assert_eq!(text(&discarded), "Deleted scratch.");
    assert!(!claude_skills.join("scratch").exists());

    let adopted = session
        .call_and_decide(
            "adopt_skill",
            json!({"id": pdf}),
            artisan_api::Decision::AllowOnce,
        )
        .await;
    assert!(
        text(&adopted).contains("Artisan now manages pdf as `local.pdf`"),
        "{adopted}"
    );
    let listed = text(&session.call("list_skills", json!({})).await);
    assert!(listed.contains("on `local.pdf`"), "{listed}");
    assert!(!listed.contains("found in a harness"), "{listed}");

    let unknown = session
        .call("adopt_skill", json!({"id": "local.pdf"}))
        .await;
    assert!(failed(&unknown), "{unknown}");
    assert!(
        text(&unknown).contains("No harness has a found skill local.pdf"),
        "a managed skill is refused without asking the user: {unknown}"
    );
    session.hub.shutdown();
}
