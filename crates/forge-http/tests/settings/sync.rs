use super::*;
use crate::sync::MachineIdentity;
use artisan_account::network::fleet::{Fleet, Preferences};
use artisan_api::{CreateProject, McpMutation, McpServer, ProjectId, SavePrompt};
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use forge_store::memories::{
    MemoryKind, MemoryName, MemoryRevision, MemoryScope, MemorySelection, NewMemory,
};
use futures::FutureExt as _;
use serde_json::json;
use std::path::Path;
use std::sync::{Arc, Mutex};
use test_support::http::StubServer;

#[derive(Default)]
struct Account {
    head: u32,
    entries: BTreeMap<String, (u32, Option<String>)>,
    pulls: Vec<u64>,
    reject_pushes: bool,
}

type Core = Arc<Mutex<Account>>;

async fn key() -> Json<Value> {
    Json(json!({"account_id":"alice","key":URL_SAFE_NO_PAD.encode([7_u8; 32])}))
}

async fn pull(State(core): State<Core>, Json(body): Json<Value>) -> Json<Value> {
    let after = body["after"].as_u64().unwrap();
    let mut account = core.lock().unwrap();
    account.pulls.push(after);
    let mut changed: Vec<_> = account
        .entries
        .iter()
        .filter(|(_, (revision, _))| u64::from(*revision) > after)
        .map(|(key, (revision, value))| json!({"key":key,"revision":revision,"value":value}))
        .collect();
    changed.sort_by_key(|entry| entry["revision"].as_u64());
    changed.truncate(3);
    Json(json!({"account_id":"alice","head":account.head,"entries":changed}))
}

async fn push(State(core): State<Core>, Json(body): Json<Value>) -> Json<Value> {
    let mut account = core.lock().unwrap();
    let mut results = Vec::new();
    for edit in body["entries"].as_array().unwrap() {
        account.head += 1;
        let revision = account.head;
        let key = edit["key"].as_str().unwrap().to_owned();
        let current = account.entries.get(&key).map_or(0, |(current, _)| *current);
        let accepted = !account.reject_pushes && (current == 0 || edit["previous"] == current);
        if accepted {
            let value = edit["value"].as_str().map(str::to_owned);
            account.entries.insert(key.clone(), (revision, value));
        }
        results.push(json!({"key":key,"revision":accepted.then_some(revision)}));
    }
    Json(json!({"results":results}))
}

async fn serve(core: Core) -> StubServer {
    StubServer::serve(
        Router::new()
            .route("/v1/editor/settings/key", post(key))
            .route("/v1/editor/settings/pull", post(pull))
            .route("/v1/editor/settings/push", post(push))
            .with_state(core),
    )
    .await
}

struct Computer {
    sync: Sync,
    data: tempfile::TempDir,
}

impl Computer {
    fn new(url: &str, id: u8) -> Self {
        Self::with_clock(url, id, artisan_api::WallClock::system())
    }

    fn with_clock(url: &str, id: u8, clock: artisan_api::WallClock) -> Self {
        let data = tempfile::tempdir().unwrap();
        let hub = Hub::new(
            forge_store::Store::open_in(
                data.path(),
                forge_store::Environment {
                    clock,
                    ..forge_store::Environment::system()
                },
            )
            .unwrap(),
            forge_engines::Engines::new(data.path()),
            data.path().to_owned(),
        );
        let identity = MachineIdentity {
            machine_id: format!("machine-{id}"),
            account_id: "alice".into(),
            secret: [id; 32],
        };
        Self {
            sync: Sync::new(identity, hub, url).unwrap(),
            data,
        }
    }

    fn hub(&self) -> &Hub {
        &self.sync.hub
    }

    async fn sync(&mut self) -> Round {
        let snapshot = self.sync.snapshot().await.unwrap();
        self.sync.reconcile(snapshot).await.unwrap()
    }

    async fn set(&self, key: &str, value: Value) {
        self.hub()
            .store()
            .set_setting(key.into(), value)
            .await
            .unwrap();
    }

    async fn setting(&self, key: &str) -> Option<Value> {
        self.hub().store().setting(key).await.unwrap()
    }

    async fn write_prompt(&self, text: &str) {
        let base_version = self.hub().store().prompt_snapshot().await.unwrap().version;
        self.hub()
            .extensions()
            .save_global_prompt(SavePrompt {
                base_version,
                text: text.into(),
            })
            .await
            .unwrap();
    }

    async fn remember(&self, scope: MemoryScope, name: &str, body: &str) {
        let memory = NewMemory::new(scope, name, MemoryKind::Feedback, "about it", body).unwrap();
        self.hub().store().remember(memory).await.unwrap();
    }

    async fn forget(&self, scope: &MemoryScope, name: &str) {
        let name = MemoryName::parse(name).unwrap();
        assert!(self.hub().store().forget(scope, &name).await.unwrap());
    }

    async fn memories(&self) -> Vec<(MemoryScope, String)> {
        let memories = self
            .hub()
            .store()
            .sync_memories(MemorySelection::All)
            .await
            .unwrap();
        memories
            .into_iter()
            .map(|memory| (memory.entry.scope, memory.body))
            .collect()
    }

    async fn project(&self, id: &str, remote: &str) -> MemoryScope {
        let path = self.data.path().join("projects").join(id);
        std::fs::create_dir_all(&path).unwrap();
        git(&path, &["init"]).await;
        git(&path, &["remote", "add", "origin", remote]).await;
        let request = CreateProject {
            id: ProjectId::from(id),
            path: path.to_str().unwrap().into(),
            name: None,
        };
        self.hub().store().create_project(request).await.unwrap();
        MemoryScope::Project(ProjectId::from(id))
    }
}

async fn git(path: &Path, args: &[&str]) {
    let mut command = tokio::process::Command::new("git");
    command.arg("-C").arg(path).args(args);
    let output = forge_engines::process::probe(command, test_support::wait::LIVENESS, 64 * 1024)
        .await
        .unwrap();
    assert!(output.status.success());
}

fn blender() -> McpServer {
    McpServer {
        name: "blender".into(),
        command: "uvx".into(),
        args: vec!["blender-mcp".into()],
        env: BTreeMap::from([("TOKEN".into(), "synthetic-token".into())]),
        ..McpServer::default()
    }
}

async fn add_extensions(desktop: &Computer) {
    desktop
        .hub()
        .mcp()
        .mutate(McpMutation::Upsert {
            previous: None,
            server: blender(),
        })
        .await
        .unwrap();
    let skill = desktop.data.path().join("deploy");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: deploy\ndescription: Ship it\n---\n",
    )
    .unwrap();
    desktop
        .hub()
        .extensions()
        .install_skill(skill, false)
        .await
        .unwrap();
    desktop
        .hub()
        .extensions()
        .set_skill_enabled("local.deploy", false)
        .await
        .unwrap();
}

#[tokio::test]
async fn one_settings_read_pairs_a_packed_skill_with_its_disabled_state() {
    let server = serve(Core::default()).await;
    let desktop = Computer::new(server.url(), 1);
    desktop.set("suggestions", json!(false)).await;
    add_extensions(&desktop).await;
    let hub = desktop.hub();
    let before = hub.store().read_count();
    let local = Local::read(hub, &mut Remotes::default(), SyncProjects::All)
        .await
        .unwrap();
    assert_eq!(
        hub.store().read_count() - before,
        1,
        "settings and global memories share a reader when no repository needs discovery"
    );
    assert!(local.values.contains_key(&Item::Skill {
        name: "deploy".into()
    }));
    assert_eq!(
        local.values[&Item::DisabledSkill {
            id: "local.deploy".into()
        }],
        true
    );
    assert_eq!(
        local.values[&Item::Setting {
            key: "suggestions".into()
        }],
        false
    );
}

#[tokio::test]
async fn every_kind_of_setting_reaches_a_new_computer_and_its_changes_come_back() {
    let core = Core::default();
    let server = serve(Arc::clone(&core)).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    desktop.set("suggestions", json!(false)).await;
    desktop.set("thread_retention_days", json!(7)).await;
    desktop.write_prompt("Keep it short.").await;
    add_extensions(&desktop).await;
    desktop
        .remember(MemoryScope::Global, "tone", "plain words")
        .await;
    let here = desktop
        .project("desktop-app", "git@github.com:artisanstreet/editor.git")
        .await;
    desktop.remember(here.clone(), "deploys", "ask first").await;
    let there = mini
        .project("mini-app", "https://github.com/ArtisanStreet/editor")
        .await;
    mini.write_prompt("").await;

    mini.sync().await;
    desktop.sync().await;
    mini.sync().await;

    assert_eq!(mini.setting("suggestions").await, Some(json!(false)));
    assert_eq!(mini.setting("thread_retention_days").await, Some(json!(7)));
    assert_eq!(
        mini.setting("global_prompt").await,
        Some(json!("Keep it short."))
    );
    assert_eq!(mini.setting("mcp_servers").await, Some(json!([blender()])));
    let catalog = mini.hub().extensions().skill_catalog().await.unwrap();
    let deploy = catalog.iter().find(|skill| skill.id == "local.deploy");
    assert!(deploy.is_some_and(|skill| !skill.enabled));
    let memories = mini.memories().await;
    assert!(memories.contains(&(MemoryScope::Global, "plain words".into())));
    assert!(memories.contains(&(there.clone(), "ask first".into())));
    for (_, value) in core.lock().unwrap().entries.values() {
        let sealed = URL_SAFE_NO_PAD.decode(value.as_ref().unwrap()).unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains("synthetic-token"));
    }

    mini.remember(there.clone(), "deploys", "never on Friday")
        .await;
    mini.forget(&MemoryScope::Global, "tone").await;
    mini.write_prompt("").await;
    mini.hub()
        .mcp()
        .mutate(McpMutation::Remove {
            previous: blender(),
        })
        .await
        .unwrap();
    mini.hub()
        .extensions()
        .retire_skill("deploy")
        .await
        .unwrap();
    mini.sync().await;
    desktop.sync().await;
    mini.sync().await;
    for computer in [&desktop, &mini] {
        assert_eq!(computer.setting("global_prompt").await, Some(json!("")));
        assert_eq!(computer.setting("mcp_servers").await, Some(json!([])));
        let packed = computer.hub().extensions().pack_skills().await.unwrap();
        assert!(packed.0.is_empty());
    }
    assert_eq!(
        desktop.memories().await,
        [(here, "never on Friday".to_owned())]
    );
    assert_eq!(
        mini.memories().await,
        [(there, "never on Friday".to_owned())]
    );
    let settled = core.lock().unwrap().head;
    desktop.sync().await;
    mini.sync().await;
    assert_eq!(core.lock().unwrap().head, settled);
}

#[tokio::test]
async fn applying_an_earlier_sync_plan_cannot_replace_a_newer_local_prompt() {
    let server = serve(Core::default()).await;
    let computer = Computer::new(server.url(), 1);
    computer.write_prompt("Initial").await;
    let local = Local::read(computer.hub(), &mut Remotes::default(), SyncProjects::All)
        .await
        .unwrap();
    computer.write_prompt("Edited during sync").await;
    let result = local
        .apply(
            computer.hub(),
            &Item::Prompt,
            Some(json!("From another computer")),
        )
        .await;
    assert_eq!(
        computer.setting("global_prompt").await,
        Some(json!("Edited during sync"))
    );
    assert!(matches!(
        result,
        Err(local::ApplyError::PromptChanged { .. })
    ));
}

#[tokio::test]
async fn a_memory_revised_on_one_computer_reaches_the_others() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    desktop
        .remember(MemoryScope::Global, "tone", "plain words")
        .await;
    desktop.sync().await;
    mini.sync().await;
    assert_eq!(
        mini.memories().await,
        [(MemoryScope::Global, "plain words".to_owned())]
    );

    let revision = MemoryRevision::new("how to write", "short sentences").unwrap();
    let name = MemoryName::parse("tone").unwrap();
    mini.hub()
        .store()
        .revise_memory(&MemoryScope::Global, &name, revision)
        .await
        .unwrap()
        .unwrap();
    mini.sync().await;
    desktop.sync().await;

    let revised = desktop
        .hub()
        .store()
        .memory(&MemoryScope::Global, &name)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            revised.entry.kind,
            revised.entry.description.as_str(),
            revised.body.as_str()
        ),
        (MemoryKind::Feedback, "how to write", "short sentences")
    );
}

async fn concurrent_edits() -> (Core, StubServer, Computer, Computer) {
    let core = Core::default();
    let server = serve(Arc::clone(&core)).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    desktop.set("suggestions", json!(true)).await;
    desktop.set("subagent_limit", json!(2)).await;
    desktop.sync().await;
    mini.sync().await;
    desktop.set("subagent_limit", json!(4)).await;
    desktop.set("suggestions", json!(false)).await;
    mini.set("subagent_limit", json!(8)).await;
    desktop.sync().await;
    (core, server, desktop, mini)
}

#[tokio::test]
async fn computers_that_changed_the_same_setting_agree_even_after_a_rejected_push() {
    let (core, _server, mut desktop, mut mini) = concurrent_edits().await;
    core.lock().unwrap().reject_pushes = true;
    assert_eq!(mini.sync().await, Round::Conflicted);
    {
        let mut account = core.lock().unwrap();
        account.reject_pushes = false;
        account.pulls.clear();
    }
    assert!(matches!(mini.sync().await, Round::Agreed(_)));
    assert_eq!(core.lock().unwrap().pulls.len(), 1);
    desktop.sync().await;
    for computer in [&desktop, &mini] {
        assert_eq!(computer.setting("subagent_limit").await, Some(json!(8)));
        assert_eq!(computer.setting("suggestions").await, Some(json!(false)));
    }
}

#[tokio::test]
async fn a_computer_that_saved_the_cursor_before_its_failed_push_recovers_on_retry() {
    let (core, _server, mut desktop, mut mini) = concurrent_edits().await;
    let advanced = core.lock().unwrap().head;
    mini.sync
        .hold(BTreeMap::new(), Some(advanced))
        .await
        .unwrap();
    assert!(matches!(mini.sync().await, Round::Agreed(_)));
    desktop.sync().await;
    assert_eq!(desktop.setting("subagent_limit").await, Some(json!(8)));
}

#[tokio::test]
async fn incoming_settings_share_a_commit_and_publish_each_change_in_order() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    mini.sync().await;
    let store = mini.hub().store().clone();
    let mut changes = store.subscribe_only(shared_setting);
    let index = *tokio::time::timeout(
        test_support::wait::LIVENESS,
        store
            .recall_index()
            .wait_for(|state| *state != forge_store::RecallIndex::Building),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(index, forge_store::RecallIndex::Built);
    desktop.set("summary_titles", json!(false)).await;
    desktop.set("suggestions", json!(false)).await;
    desktop.set("subagent_limit", json!(4)).await;
    desktop.sync().await;
    let commits = store.commits();
    let head = store.head();
    mini.sync().await;
    assert_eq!(
        store.commits() - commits,
        2,
        "one settings commit and one cursor commit"
    );
    for (index, (key, value)) in [
        ("subagent_limit", json!(4)),
        ("suggestions", json!(false)),
        ("summary_titles", json!(false)),
    ]
    .into_iter()
    .enumerate()
    {
        let event = tokio::time::timeout(test_support::wait::LIVENESS, changes.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.seq, Some(head + index as u64 + 1));
        assert_eq!(
            event.event,
            Event::Setting {
                key: key.into(),
                value: value.clone()
            }
        );
        assert_eq!(mini.setting(key).await, Some(value));
    }
}

#[tokio::test]
async fn a_skill_sync_publishes_complete_lists_and_preserves_local_choices() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    let key = "disabled_skills";
    mini.set(key, json!(["local.mine"])).await;
    desktop
        .set(key, json!(["local.a", "local.b", "local.c"]))
        .await;
    desktop.sync().await;
    let store = mini.hub().store().clone();
    let before = store.head();
    mini.sync().await;
    assert_eq!(
        mini.setting(key).await,
        Some(json!(["local.a", "local.b", "local.c", "local.mine"]))
    );
    assert_eq!(store.head() - before, 1);
    desktop.sync().await;
    desktop
        .set(key, json!(["local.c", "local.d", "local.e", "local.mine"]))
        .await;
    desktop.sync().await;
    let before = store.head();
    mini.sync().await;
    assert_eq!(mini.setting(key).await, desktop.setting(key).await);
    assert_eq!(store.head() - before, 2);
}

#[tokio::test]
async fn engine_sync_keeps_maps_separate_and_retries_malformed_groups_individually() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    let harnesses = artisan_api::HARNESS_CONFIGS_KEY;
    let groups = artisan_api::MODEL_GROUPS_KEY;
    let local = json!({"engine":"opencode","model":"local"});
    let claude = json!({"engine":"claude","model":"a"});
    let codex = json!({"engine":"codex","model":"b"});
    mini.set(harnesses, json!({"opencode":local})).await;
    desktop
        .set(harnesses, json!({"claude":claude,"codex":codex}))
        .await;
    desktop
        .set(groups, json!({"claude":{"a":true},"codex":{"b":false}}))
        .await;
    desktop.sync().await;
    let store = mini.hub().store().clone();
    let before = store.head();
    mini.sync().await;
    assert_eq!(
        mini.setting(harnesses).await,
        Some(json!({"opencode":local,"claude":claude,"codex":codex}))
    );
    assert_eq!(mini.setting(groups).await, desktop.setting(groups).await);
    assert_eq!(store.head() - before, 2);
    desktop.sync().await;
    desktop
        .set(groups, json!({"claude":{"a":false},"codex":{"b":1}}))
        .await;
    desktop.set(harnesses, json!({"opencode":local})).await;
    desktop.sync().await;
    let before = store.head();
    mini.sync().await;
    assert_eq!(
        mini.setting(harnesses).await,
        Some(json!({"opencode":local}))
    );
    assert_eq!(
        mini.setting(groups).await,
        Some(json!({"claude":{"a":false},"codex":{"b":false}}))
    );
    assert_eq!(store.head() - before, 2);
}

#[tokio::test]
async fn model_sync_publishes_one_map_per_phase_and_keeps_other_models() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    let key = artisan_api::MODEL_CONFIGS_KEY;
    let model = |name: &str| json!({"engine": EngineId::Claude, "model":name});
    mini.set(key, json!({"local":model("local")})).await;
    desktop
        .set(key, json!({"a":model("a"), "b":model("b"), "c":model("c")}))
        .await;
    desktop.sync().await;
    let store = mini.hub().store().clone();
    let before = store.head();
    mini.sync().await;
    assert_eq!(
        mini.setting(key).await,
        Some(json!({"local":model("local"),"a":model("a"),"b":model("b"),"c":model("c")}))
    );
    assert_eq!(
        store.head() - before,
        1,
        "publish the complete model map together"
    );
    desktop.sync().await;
    desktop
        .set(
            key,
            json!({"local":model("local"),"c":model("c"),"d":model("d"),"e":model("e")}),
        )
        .await;
    desktop.sync().await;
    let before = store.head();
    mini.sync().await;
    assert_eq!(mini.setting(key).await, desktop.setting(key).await);
    assert_eq!(
        store.head() - before,
        2,
        "remove old models before adding new ones"
    );
}

#[tokio::test]
async fn model_sync_keeps_valid_preferences_around_an_unreadable_one() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    let key = artisan_api::MODEL_CONFIGS_KEY;
    let first = json!({"engine":EngineId::Claude,"model":"a"});
    let last = json!({"engine":EngineId::Claude,"model":"c"});
    desktop
        .set(key, json!({"a":first,"b":false,"c":last}))
        .await;
    desktop.sync().await;
    mini.sync().await;
    assert_eq!(mini.setting(key).await, Some(json!({"a":first,"c":last})));
    desktop
        .set(key, json!({"a":first,"b":first,"c":last}))
        .await;
    desktop.sync().await;
    mini.sync().await;
    assert_eq!(mini.setting(key).await, desktop.setting(key).await);
}

#[tokio::test]
async fn model_sync_retries_individually_if_only_some_models_fit() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    let key = artisan_api::MODEL_CONFIGS_KEY;
    let small = json!({"engine":EngineId::Claude,"model":"a"});
    let large = json!({"engine":EngineId::Claude,"options":{"template":"x".repeat(128 * 1024)}});
    let room = usize::try_from(forge_store::SETTINGS_BYTES).unwrap();
    mini.set("reserved", Value::String("x".repeat(room - 64 * 1024)))
        .await;
    desktop
        .set(key, json!({"a":small,"b":large,"c":small}))
        .await;
    desktop.sync().await;
    mini.sync().await;
    assert_eq!(mini.setting(key).await, Some(json!({"a":small,"c":small})));
    mini.set("reserved", Value::Null).await;
    mini.sync().await;
    assert_eq!(mini.setting(key).await, desktop.setting(key).await);
}

#[tokio::test]
async fn two_checkouts_of_the_same_repository_break_memory_ties_by_project_id() {
    let server = serve(Core::default()).await;
    let clock = artisan_api::WallClock::new(|| 1_700_000_000_000);
    let mut desktop = Computer::with_clock(server.url(), 1, clock);
    let mut mini = Computer::new(server.url(), 2);
    let remote = "https://github.com/artisanstreet/editor";
    let last = desktop.project("z-editor", remote).await;
    let first = desktop.project("a-editor", remote).await;
    let there = mini.project("mini-editor", remote).await;
    desktop.remember(last, "style", "tabs").await;
    desktop.remember(first, "style", "spaces").await;
    desktop
        .remember(MemoryScope::Global, "style", "global")
        .await;
    desktop.sync().await;
    mini.sync().await;

    let memories = mini.memories().await;
    assert_eq!(memories.len(), 2);
    assert!(memories.contains(&(there, "tabs".to_owned())));
    assert!(memories.contains(&(MemoryScope::Global, "global".to_owned())));
}

#[tokio::test]
async fn a_projects_memories_wait_until_the_computer_has_the_project() {
    let core = Core::default();
    let server = serve(Arc::clone(&core)).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    let remote = "https://github.com/artisanstreet/editor";
    let here = desktop.project("desktop-app", remote).await;
    desktop.remember(here.clone(), "deploys", "ask first").await;
    desktop.sync().await;
    mini.sync().await;
    let store = mini.hub().store().clone();
    tokio::time::timeout(
        test_support::wait::LIVENESS,
        store
            .recall_index()
            .wait_for(|state| *state != forge_store::RecallIndex::Building),
    )
    .await
    .unwrap()
    .unwrap();
    let commits = store.commits();
    mini.sync().await;
    mini.sync().await;
    assert_eq!(store.commits() - commits, 0, "waiting for the same project");
    assert!(mini.memories().await.is_empty());
    assert_eq!(core.lock().unwrap().head, 1);
    desktop
        .remember(here, "deploys", "check the staging build")
        .await;
    desktop.sync().await;
    mini.sync().await;
    assert_eq!(
        store.account_settings("alice").await.unwrap().cursor,
        Some(2)
    );
    let there = mini.project("mini-app", remote).await;
    mini.sync().await;
    assert_eq!(
        mini.memories().await,
        [(there, "check the staging build".to_owned())]
    );
}

#[tokio::test]
async fn sync_stops_on_the_page_that_reaches_the_account_head() {
    let core = Core::default();
    let server = serve(Arc::clone(&core)).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    desktop.set("suggestions", json!(false)).await;
    desktop.sync().await;
    core.lock().unwrap().pulls.clear();

    mini.sync().await;
    assert_eq!(core.lock().unwrap().pulls, [0]);
    assert_eq!(mini.setting("suggestions").await, Some(json!(false)));

    for index in 0..10 {
        let name = format!("note-{index}");
        desktop.remember(MemoryScope::Global, &name, &name).await;
    }
    desktop.sync().await;
    core.lock().unwrap().pulls.clear();

    mini.sync().await;
    assert_eq!(core.lock().unwrap().pulls, [1, 4, 7, 10]);
    assert_eq!(mini.memories().await.len(), 10);
}

#[tokio::test]
async fn sync_follows_a_short_page_until_a_revision_gap_is_confirmed_empty() {
    let core = Core::default();
    let server = serve(Arc::clone(&core)).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    desktop.set("suggestions", json!(false)).await;
    desktop.sync().await;
    {
        let mut account = core.lock().unwrap();
        account.head += 1;
        account.pulls.clear();
    }

    mini.sync().await;
    assert_eq!(core.lock().unwrap().pulls, [0, 1]);
    assert_eq!(mini.setting("suggestions").await, Some(json!(false)));
    let joined = mini.hub().store().account_settings("alice").await.unwrap();
    assert_eq!(joined.cursor, Some(2));
}

#[tokio::test]
async fn sync_records_joining_and_catching_up_then_leaves_the_writer_free() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let store = desktop.hub().store().clone();
    desktop.sync().await;
    let joined = store.account_settings("alice").await.unwrap();
    assert_eq!(joined.cursor, Some(0));

    desktop.set("suggestions", json!(false)).await;
    desktop.sync().await;
    desktop.sync().await;
    let settled = store.account_settings("alice").await.unwrap();
    assert_eq!(settled.cursor, Some(1));

    let built = *tokio::time::timeout(
        test_support::wait::LIVENESS,
        store
            .recall_index()
            .wait_for(|state| *state != forge_store::RecallIndex::Building),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(built, forge_store::RecallIndex::Built);
    let commits = store.commits();
    let before = store.read_count();
    desktop.sync().await;
    let round_reads = store.read_count() - before;

    let credential = MachineCredential::new("alice".into(), "machine-1".into(), [1; 32]);
    let client = CoreMachineClient::new(server.url(), credential).unwrap();
    let before = store.read_count();
    let covered = synchronize(&mut desktop.sync, &client, &mut None)
        .await
        .unwrap();
    assert!(covered.is_some());
    assert_eq!(store.read_count() - before, round_reads);
    let before = store.read_count();
    install_engines(desktop.hub(), covered).await;
    assert_eq!(store.read_count() - before, 0, "no idle provisioning read");
    assert_eq!(store.commits(), commits);
    assert_eq!(store.account_settings("alice").await.unwrap(), settled);
}

#[tokio::test]
async fn provisioning_rechecks_enabled_absent_engines_and_switches_edited_since_sync() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let credential = MachineCredential::new("alice".into(), "machine-1".into(), [1; 32]);
    let client = CoreMachineClient::new(server.url(), credential).unwrap();
    let key = EngineId::Claude.enabled_setting();
    desktop.set(key, json!(true)).await;
    desktop.sync().await;
    let enabled = synchronize(&mut desktop.sync, &client, &mut None)
        .await
        .unwrap()
        .unwrap();
    assert!(enabled.needs_check(desktop.hub()));
    desktop.set(key, json!(false)).await;
    desktop.sync().await;
    let disabled = synchronize(&mut desktop.sync, &client, &mut None)
        .await
        .unwrap()
        .unwrap();
    assert!(!disabled.needs_check(desktop.hub()));
    let store = desktop.hub().store();
    let before = store.read_count();
    install_engines(desktop.hub(), Some(enabled)).await;
    install_engines(desktop.hub(), None).await;
    assert_eq!(
        store.read_count() - before,
        2,
        "a stale or missing round needs fresh switches"
    );
    desktop.set(key, json!(true)).await;
    assert!(disabled.needs_check(desktop.hub()));
}

#[tokio::test]
async fn a_burst_of_edits_pulls_once_and_a_change_during_sync_still_wakes_the_next_turn() {
    let core = Core::default();
    let server = serve(Arc::clone(&core)).await;
    let mut desktop = Computer::new(server.url(), 1);
    desktop.sync().await;
    core.lock().unwrap().pulls.clear();
    let credential = MachineCredential::new("alice".into(), "machine-1".into(), [1; 32]);
    let client = CoreMachineClient::new(server.url(), credential).unwrap();
    let store = desktop.hub().store().clone();
    let mut changes = store.subscribe_only(shared_setting);
    for limit in 1..=10 {
        desktop.set("subagent_limit", json!(limit)).await;
    }
    let mut covered = None;
    for _ in 0..10 {
        if changed(&mut changes, covered).now_or_never().is_none() {
            break;
        }
        covered = synchronize(&mut desktop.sync, &client, &mut None)
            .await
            .unwrap();
    }
    assert_eq!(core.lock().unwrap().pulls, [0]);
    let mut mini = Computer::new(server.url(), 2);
    mini.sync().await;
    assert_eq!(mini.setting("subagent_limit").await, Some(json!(10)));

    mini.set("subagent_limit", json!(11)).await;
    mini.sync().await;
    let covered = synchronize(&mut desktop.sync, &client, &mut None)
        .await
        .unwrap();
    assert_eq!(desktop.setting("subagent_limit").await, Some(json!(11)));
    assert!(changed(&mut changes, covered).now_or_never().is_some());
    assert!(changes.is_empty());

    store.publish_live(Event::Setting {
        key: "suggestions".into(),
        value: json!(false),
    });
    assert!(changed(&mut changes, covered).now_or_never().is_some());
}

#[tokio::test]
async fn exhausted_conflicts_leave_a_queued_edit_ready_to_retry() {
    let core = Core::default();
    let server = serve(Arc::clone(&core)).await;
    let mut desktop = Computer::new(server.url(), 1);
    desktop.sync().await;
    let credential = MachineCredential::new("alice".into(), "machine-1".into(), [1; 32]);
    let client = CoreMachineClient::new(server.url(), credential).unwrap();
    let mut changes = desktop.hub().store().subscribe_only(shared_setting);
    desktop.set("subagent_limit", json!(2)).await;
    desktop.set("subagent_limit", json!(4)).await;
    assert!(changed(&mut changes, None).now_or_never().is_some());
    core.lock().unwrap().reject_pushes = true;
    let covered = synchronize(&mut desktop.sync, &client, &mut None)
        .await
        .unwrap();
    assert!(changed(&mut changes, covered).now_or_never().is_some());
    core.lock().unwrap().reject_pushes = false;
    synchronize(&mut desktop.sync, &client, &mut None)
        .await
        .unwrap();
    let mut mini = Computer::new(server.url(), 2);
    mini.sync().await;
    assert_eq!(mini.setting("subagent_limit").await, Some(json!(4)));
}

#[tokio::test]
async fn an_older_core_still_shares_the_fleet_settings() {
    let requests = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let count = Arc::clone(&requests);
    let server = StubServer::serve(
        Router::new()
            .route(
                "/v1/config/fleet",
                get(move || async move {
                    let revision = count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                    let mut preferences = Preferences::default();
                    preferences.record("suggestions", &json!(revision == 2));
                    Json(Fleet {
                        revision,
                        preferences,
                    })
                }),
            )
            .fallback(|| async { StatusCode::NOT_FOUND }),
    )
    .await;
    let mut mini = Computer::new(server.url(), 2);
    let credential = MachineCredential::new("alice".into(), "machine-2".into(), [2; 32]);
    let client = CoreMachineClient::new(server.url(), credential).unwrap();
    let mut applied = None;
    for turn in 1..=3 {
        if turn == 3 {
            mini.hub()
                .store()
                .hold_account_settings("alice", BTreeMap::new(), Some(7))
                .await
                .unwrap();
        }
        let covered = synchronize(&mut mini.sync, &client, &mut applied)
            .await
            .unwrap();
        assert_eq!(covered, None);
        assert_eq!(requests.load(std::sync::atomic::Ordering::Relaxed), turn);
        assert_eq!(mini.setting("suggestions").await, Some(json!(turn == 2)));
    }
}

#[tokio::test]
async fn an_unchanged_fleet_without_a_sync_cursor_reads_account_state_once() {
    let server = StubServer::serve(
        Router::new()
            .route(
                "/v1/config/fleet",
                get(|| async {
                    Json(Fleet {
                        revision: 1,
                        preferences: Preferences::default(),
                    })
                }),
            )
            .fallback(|| async { StatusCode::NOT_FOUND }),
    )
    .await;
    let mut mini = Computer::new(server.url(), 2);
    let credential = MachineCredential::new("alice".into(), "machine-2".into(), [2; 32]);
    let client = CoreMachineClient::new(server.url(), credential).unwrap();
    let mut applied = None;
    synchronize(&mut mini.sync, &client, &mut applied)
        .await
        .unwrap();
    let store = mini.hub().store().clone();
    let before = store.read_count();
    let covered = synchronize(&mut mini.sync, &client, &mut applied)
        .await
        .unwrap();
    assert_eq!(covered, None);
    assert_eq!(store.read_count() - before, 1);
}

#[tokio::test]
async fn a_first_memory_uses_the_remote_set_after_idle_sync_and_removing_the_last_one_propagates() {
    let server = serve(Core::default()).await;
    let mut desktop = Computer::new(server.url(), 1);
    let mut mini = Computer::new(server.url(), 2);
    let remote = "https://github.com/artisanstreet/editor";
    let here = desktop
        .project("desktop-app", "https://github.com/artisanstreet/demo")
        .await;
    desktop.set("suggestions", json!(false)).await;
    desktop.sync().await;
    desktop.sync().await;
    git(
        &desktop.data.path().join("projects/desktop-app"),
        &["remote", "set-url", "origin", remote],
    )
    .await;
    let there = mini.project("mini-app", remote).await;
    desktop.remember(here.clone(), "deploys", "ask first").await;
    desktop.sync().await;
    mini.sync().await;
    assert_eq!(mini.memories().await, [(there, "ask first".to_owned())]);
    desktop.forget(&here, "deploys").await;
    desktop.sync().await;
    mini.sync().await;
    assert!(mini.memories().await.is_empty());
}
