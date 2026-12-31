use super::*;
use artisan_api::{McpServerIssue, McpServerOrigin, McpServerProblem, NoticeKind};

async fn cards_after_turn(fixture: &Fixture) -> Vec<Vec<String>> {
    fixture
        .hub
        .send_message(&fixture.thread_id, message("go"))
        .await
        .unwrap();
    fixture.settled().await;
    fixture
        .items()
        .await
        .into_iter()
        .filter_map(|item| {
            let ItemKind::Notice {
                kind: NoticeKind::McpServers { servers },
                ..
            } = item.kind
            else {
                return None;
            };
            Some(servers.into_iter().map(|server| server.name).collect())
        })
        .collect()
}

#[tokio::test]
async fn launch_warnings_follow_configured_order_and_sign_in_takes_priority() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let hub = &fixture.hub;
    hub.store().set_setting(
        artisan_api::MCP_AUTH_KEY.into(),
        serde_json::json!({"wiki":"needs_token", "docs":"needs_sign_in", "mail":"signed_in", "old":"needs_token"}),
    ).await.unwrap();
    let configured = ["wiki", "notes", "mail", "docs", "boards"].map(String::from);
    let all = hub
        .mcp()
        .issues(
            configured.to_vec(),
            configured.iter().map(String::as_str).collect(),
        )
        .await;
    let answering = vec!["wiki", "docs", "notes", "boards"];
    let issues = hub.mcp().issues(configured.into(), answering).await;
    assert_eq!(
        issues
            .iter()
            .map(|issue| (issue.name.as_str(), &issue.problem))
            .collect::<Vec<_>>(),
        [
            ("wiki", &McpServerProblem::NeedsToken),
            ("mail", &McpServerProblem::NoAnswer),
            ("docs", &McpServerProblem::NeedsSignIn)
        ]
    );
    assert_eq!(all, [issues[0].clone(), issues[2].clone()]);
    hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_auxiliary_launch_keeps_the_server_without_reading_its_warning_status() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let hub = &fixture.hub;
    let store = hub.store();
    store
        .save_prompt_version(0, "Use the docs".into())
        .await
        .unwrap()
        .unwrap();
    store
        .set_setting(
            "mcp_servers".into(),
            serde_json::json!([{ "name": "docs", "command": "local" }]),
        )
        .await
        .unwrap();
    store
        .set_setting(
            artisan_api::MCP_AUTH_KEY.into(),
            serde_json::json!({"docs": "needs_token"}),
        )
        .await
        .unwrap();
    let thread = fixture.thread().await;
    let binary = hub.engines().lease(thread.config.engine).unwrap();
    let launch = async |purpose| {
        let before = store.read_count();
        let prepared = run::prepare(
            hub,
            &thread,
            purpose,
            &launch::LaunchSession::fresh(),
            forge_engines::UserInput::default(),
            Some(binary.path().to_path_buf()),
            &artisan_api::Seat::Primary,
        )
        .await
        .unwrap();
        let reads = store.read_count() - before;
        assert!(
            prepared
                .turn
                .launch
                .mcp_servers
                .iter()
                .any(|server| server.name == "docs")
        );
        (prepared.mcp_issues, reads)
    };
    let (warnings, turn_reads) = launch(run::Purpose::Turn).await;
    let (omitted, auxiliary_reads) = launch(run::Purpose::Auxiliary).await;
    assert!(matches!(
        warnings.as_deref(),
        Some([issue]) if issue.name == "docs" && issue.problem == McpServerProblem::NeedsToken
    ));
    assert!(omitted.is_none());
    assert_eq!(turn_reads, auxiliary_reads + 1);
    hub.shutdown();
}

#[tokio::test]
async fn a_thread_warns_about_mcp_servers_once_until_the_problems_change() {
    let reported = Arc::new(Mutex::new(vec!["notion"]));
    let reports = Arc::clone(&reported);
    let fixture = fixture(Arc::new(move |_, io| {
        let servers: Vec<_> = reports
            .lock()
            .unwrap()
            .iter()
            .map(|name| McpServerIssue {
                name: (*name).to_owned(),
                origin: McpServerOrigin::Engine,
                problem: McpServerProblem::NeedsSignIn,
            })
            .collect();
        Box::pin(async move {
            io.emit(EngineEvent::McpServers(servers.clone())).await;
            io.emit(EngineEvent::McpServers(servers)).await;
            Outcome::done()
        })
    }))
    .await;
    fixture
        .hub
        .store()
        .set_setting(
            "mcp_servers".to_owned(),
            serde_json::json!([{ "name": "linear", "url": "http://127.0.0.1:9/mcp" }]),
        )
        .await
        .unwrap();

    assert_eq!(cards_after_turn(&fixture).await, [["linear", "notion"]]);
    assert_eq!(cards_after_turn(&fixture).await, [["linear", "notion"]]);

    reported.lock().unwrap().clear();
    assert_eq!(
        cards_after_turn(&fixture).await,
        [vec!["linear", "notion"], vec!["linear"]]
    );
}
