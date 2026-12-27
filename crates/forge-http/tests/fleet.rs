use super::{CoreMachineClient, Fleet, Hub, McpMutation, McpServer, PROMPT, reconcile};
use artisan_account::MachineCredential;
use artisan_account::network::fleet::{DEFAULT_ENGINE, Preferences};
use artisan_api::{EngineConfig, EngineId};
use serde_json::json;
use test_support::http::StubServer;

#[tokio::test]
async fn restoring_engine_switches_together_keeps_other_settings_and_skips_a_repeat_write() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        forge_store::Store::open(dir.path()).unwrap(),
        forge_engines::Engines::new(dir.path()),
        dir.path().to_owned(),
    );
    let store = hub.store();
    store
        .set_setting("claude_enabled".into(), true.into())
        .await
        .unwrap();
    let mut preferences = Preferences::default();
    preferences.record("antigravity_enabled", &json!(false));
    preferences.record("claude_enabled", &json!(true));
    preferences.record("codex_enabled", &json!(true));
    preferences.record(PROMPT, &json!("Check your work."));
    preferences.record("summary_titles", &json!(false));
    let fleet = Fleet {
        revision: 1,
        preferences,
    };
    let start = store.head();
    super::apply(&hub, &fleet).await.unwrap();
    assert_eq!(store.head() - start, 5);
    let reads = store.read_count();
    let commits = store.commits();
    super::apply(&hub, &fleet).await.unwrap();
    assert_eq!(store.read_count() - reads, 3);
    assert_eq!(store.commits(), commits);
    assert_eq!(
        store.setting("antigravity_enabled").await.unwrap(),
        Some(json!(false))
    );
    assert_eq!(
        store.setting("claude_enabled").await.unwrap(),
        Some(json!(true))
    );
    assert_eq!(
        store.setting("codex_enabled").await.unwrap(),
        Some(json!(true))
    );
    assert_eq!(
        store.setting("summary_titles").await.unwrap(),
        Some(json!(false))
    );
    assert_eq!(
        store.prompt_snapshot().await.unwrap().text.as_deref(),
        Some("Check your work.")
    );
}

#[tokio::test]
async fn empty_extension_maps_preserve_local_choices_without_loading_either_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        forge_store::Store::open(dir.path()).unwrap(),
        forge_engines::Engines::new(dir.path()),
        dir.path().to_owned(),
    );
    let store = hub.store();
    store
        .set_skill_enabled("local.deploy".into(), false)
        .await
        .unwrap();
    let local = json!([{"name":"tools","command":"local-tools"}]);
    store
        .set_setting("mcp_servers".into(), local.clone())
        .await
        .unwrap();
    let mut preferences = Preferences::default();
    preferences.remember_skills(&[]);
    preferences.remember_servers(&[]);
    let before = store.read_count();
    super::apply(
        &hub,
        &Fleet {
            revision: 1,
            preferences,
        },
    )
    .await
    .unwrap();
    assert_eq!(store.read_count() - before, 0);
    assert_eq!(
        store.setting("disabled_skills").await.unwrap(),
        Some(json!(["local.deploy"]))
    );
    assert_eq!(store.setting("mcp_servers").await.unwrap(), Some(local));
}

#[tokio::test]
async fn restoring_unsorted_servers_keeps_private_and_unmentioned_entries() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        forge_store::Store::open(dir.path()).unwrap(),
        forge_engines::Engines::new(dir.path()),
        dir.path().to_owned(),
    );
    let public = |name: &str| McpServer {
        name: name.into(),
        url: Some("https://example.org/mcp".into()),
        ..McpServer::default()
    };
    let private = McpServer {
        name: "docs".into(),
        command: "local-docs".into(),
        ..McpServer::default()
    };
    let local = json!([
        public("wiki"),
        private,
        public("calendar"),
        public("docs"),
        public("mail")
    ]);
    hub.store()
        .set_setting("mcp_servers".into(), local)
        .await
        .unwrap();
    let changed = McpServer {
        disabled: true,
        ..public("wiki")
    };
    super::apply_servers(
        &hub,
        std::collections::BTreeMap::from([
            ("boards".into(), Some(public("boards"))),
            ("docs".into(), None),
            ("mail".into(), None),
            ("wiki".into(), Some(changed.clone())),
        ]),
    )
    .await
    .unwrap();
    assert_eq!(
        hub.store().setting("mcp_servers").await.unwrap(),
        Some(json!([
            public("boards"),
            public("calendar"),
            private,
            public("docs"),
            changed
        ]))
    );
}

#[tokio::test]
async fn restoring_a_skill_switch_does_not_rescan_the_catalog_after_reconciliation() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        forge_store::Store::open(dir.path()).unwrap(),
        forge_engines::Engines::new(dir.path()),
        dir.path().to_owned(),
    );
    let skill = dir.path().join("review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: review\ndescription: Review this change\n---\n",
    )
    .unwrap();
    hub.extensions().install_skill(skill, false).await.unwrap();
    let before = hub.store().read_count();
    super::apply_skills(
        &hub,
        &std::collections::BTreeMap::from([("local.review".into(), false)]),
    )
    .await
    .unwrap();
    let reads = hub.store().read_count() - before;
    let catalog = hub.extensions().skill_catalog().await.unwrap();
    assert!(
        catalog
            .iter()
            .any(|entry| entry.id == "local.review" && !entry.enabled)
    );
    assert!(reads <= 3, "switching one skill used {reads} reads");
}

#[tokio::test]
async fn restoring_a_fleet_keeps_this_forges_private_servers_and_existing_prompt_revision() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        forge_store::Store::open(dir.path()).unwrap(),
        forge_engines::Engines::new(dir.path()),
        dir.path().to_owned(),
    );
    let local = McpServer {
        name: "docs".into(),
        command: "local-docs".into(),
        ..McpServer::default()
    };
    hub.mcp()
        .mutate(McpMutation::Upsert {
            previous: None,
            server: local.clone(),
        })
        .await
        .unwrap();
    let public = McpServer {
        name: "issues".into(),
        url: Some("https://example.org/mcp".into()),
        ..McpServer::default()
    };
    let mut preferences = Preferences::default();
    let mut engine = EngineConfig::new(EngineId::Codex);
    engine.model = Some("preferred".into());
    preferences.record(DEFAULT_ENGINE, &json!(engine));
    preferences.record(PROMPT, &json!("Run the local tests."));
    preferences.remember_servers(&[
        public.clone(),
        McpServer {
            name: local.name.clone(),
            ..public.clone()
        },
    ]);
    preferences.complete_setup();
    let (publisher, reader) = tokio::sync::watch::channel(Fleet {
        revision: 1,
        preferences,
    });
    let server = StubServer::serve(axum::Router::new().route(
        "/v1/config/fleet",
        axum::routing::get(move || async move { axum::Json(reader.borrow().clone()) }),
    ))
    .await;
    let client = CoreMachineClient::new(
        server.url(),
        MachineCredential::new("account".into(), "second".into(), [19; 32]),
    )
    .unwrap();
    let mut revision = None;
    reconcile(&hub, &client, &mut revision).await.unwrap();
    let store = hub.store();
    assert_eq!(
        store.setting(DEFAULT_ENGINE).await.unwrap(),
        Some(json!(engine))
    );
    let prompt = hub.extensions().global_prompt().await.unwrap();
    assert_eq!(prompt.text, "Run the local tests.");
    let servers = store.setting("mcp_servers").await.unwrap().unwrap();
    let servers: Vec<McpServer> = serde_json::from_value(servers).unwrap();
    assert!(servers.contains(&local));
    assert!(servers.contains(&public));

    publisher.send_modify(|fleet| {
        fleet.revision += 1;
        fleet
            .preferences
            .change_server(&McpMutation::Remove { previous: public });
    });
    reconcile(&hub, &client, &mut revision).await.unwrap();
    assert_eq!(
        store.setting("mcp_servers").await.unwrap(),
        Some(json!([local]))
    );
    assert_eq!(
        store.prompt_snapshot().await.unwrap().version,
        prompt.version
    );
}
