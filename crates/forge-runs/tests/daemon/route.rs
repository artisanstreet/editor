#![cfg(test)]

use super::*;
use artisan_api::daemon::{ENABLED, PROFILE, Role};
use serde_json::json;

fn catalog(_: &Engines, engine: EngineId) -> artisan_api::EngineStatus {
    serde_json::from_value(json!({
        "engine": engine,
        "install":{"state":"installed","version":"1"},
        "sign_in":{"state":"signed_in"},
        "models":[{"id":"ollama/local","name":"Local","supports_images":true},{"id":"second","name":"Second"}],
        "default_model":"ollama/local"
    })).unwrap()
}

pub(super) async fn setup(script: Script) -> Fixture {
    let harness: Arc<dyn Harness> = Arc::new(Scripted(script));
    setup_with(harness).await
}

pub(super) async fn setup_with(harness: Arc<dyn Harness>) -> Fixture {
    let mut fixture = fixture_in(
        EngineId::Claude,
        Arc::new(move |_| Arc::clone(&harness)),
        Surroundings {
            catalog,
            ..Surroundings::system()
        },
        None,
    )
    .await;
    let hub = &fixture.hub;
    let store = hub.store();
    let thread = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    for engine in EngineId::ALL {
        if engine != EngineId::Claude {
            install_fake(fixture.dir.path(), engine);
        }
        store
            .set_setting(engine.enabled_setting().to_owned(), true.into())
            .await
            .unwrap();
    }
    store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    fixture.thread_id = store
        .create_thread(CreateThread {
            id: thread.project_id.conversation(),
            project_id: thread.project_id,
            config: thread.config,
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id;
    fixture
}

#[tokio::test]
async fn late_replies_require_an_enabled_daemon_and_the_original_profile() {
    let fixture = standby_fixture(Arc::new(|_, _| panic!("no requests expected"))).await;
    let hub = &fixture.hub;
    let store = hub.store();
    let project = ProjectId::scratch();
    let original = hub.daemon_profile().await.unwrap();
    let accepts = || hub.accepts_daemon_reply(&project, &original);

    assert!(!accepts().await.unwrap());
    store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    assert!(accepts().await.unwrap());
    store
        .set_setting(PROFILE.into(), json!({"personality": "Brief"}))
        .await
        .unwrap();
    assert!(!accepts().await.unwrap());
    store
        .set_setting(PROFILE.into(), json!({"name": ""}))
        .await
        .unwrap();
    assert!(matches!(
        accepts().await,
        Err(daemon::RouteError::Profile(_))
    ));
    store
        .set_setting(ENABLED.into(), false.into())
        .await
        .unwrap();
    assert!(!accepts().await.unwrap());
    hub.stop(test_support::wait::LIVENESS).await;
}

async fn ask(fixture: &Fixture, text: &str) {
    fixture
        .hub
        .send_message(&fixture.thread_id, message(text))
        .await
        .unwrap();
    fixture.settled().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_voice_changes_in_place_without_resending_unchanged_instructions_on_warm_turns() {
    let (sent, mut received) = mpsc::unbounded_channel();
    let fixture = setup(Arc::new(move |turn, io| {
        let sent = sent.clone();
        Box::pin(async move {
            let key = turn.input.id.to_string();
            sent.send((turn.engine, turn.session_id, turn.input.text))
                .unwrap();
            io.emit(reply(&key, "You picked vermilion.")).await;
            Outcome::done()
        })
    }))
    .await;
    let store = fixture.hub.store();
    ask(&fixture, "Use vermilion").await;
    assert_eq!(received.try_recv().unwrap().0, EngineId::Claude);
    store
        .set_setting(PROFILE.into(), json!({"personality":"Reply in Norwegian"}))
        .await
        .unwrap();
    ask(&fixture, "Hello").await;
    let (_, session, text) = received.try_recv().unwrap();
    assert_eq!(session.as_deref(), Some("session"));
    assert!(text.contains("Reply in Norwegian"));
    assert!(!text.contains("You picked vermilion."));
    ask(&fixture, "Is it the same color?").await;
    let (_, session, text) = received.try_recv().unwrap();
    assert_eq!(session.as_deref(), Some("session"));
    assert_eq!(text, "Is it the same color?");
    for engine in [EngineId::Codex, EngineId::Antigravity, EngineId::OpenCode] {
        store.set_setting(PROFILE.into(),json!({"personality":"Keep it brief","roles":{"project":{"preferred":{"engine":engine,"model":"ollama/local"}}}})).await.unwrap();
        ask(&fixture, "Which color?").await;
        let (used, session, text) = received.try_recv().unwrap();
        assert_eq!(used, engine);
        assert!(session.is_none());
        assert!(text.contains("Keep it brief") && text.contains("You picked vermilion."));
        assert_eq!(text.matches("Use vermilion").count(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quota_rejection_and_an_overload_skip_blocked_models_and_recover_in_order() {
    let (sent, mut received) = mpsc::unbounded_channel();
    let fixture = setup(Arc::new(move |turn, io| {
        let sent = sent.clone();
        Box::pin(async move {
            sent.send((turn.engine, turn.input.text)).unwrap();
            match turn.engine {
                EngineId::Claude => {
                    return Outcome::retryable(
                        "no capacity",
                        forge_engines::Retry::UsageLimit { resets_at: None },
                    );
                }
                EngineId::Codex => {
                    return Outcome::retryable("busy", forge_engines::Retry::Overloaded);
                }
                EngineId::OpenCode => io.emit(reply("final", "Recovered")).await,
                EngineId::Antigravity => unreachable!("an available local fallback has priority"),
            }
            Outcome::done()
        })
    }))
    .await;
    fixture
        .hub
        .store()
        .set_setting(
            PROFILE.into(),
            json!({"roles":{"project":{
                "preferred":{"engine":EngineId::Claude,"model":"ollama/local"},
                "fallbacks":[
                    {"engine":EngineId::Claude,"model":"second"},
                    {"engine":EngineId::Codex,"model":"ollama/local"},
                    {"engine":EngineId::OpenCode,"model":"ollama/local"},
                    {"engine":EngineId::Antigravity,"model":"ollama/local"}
                ]
            }}}),
        )
        .await
        .unwrap();
    ask(&fixture, "Check the button").await;
    for expected in [EngineId::Claude, EngineId::Codex, EngineId::OpenCode] {
        let (engine, text) = received.try_recv().unwrap();
        assert_eq!(engine, expected);
        assert_eq!(text.matches("Check the button").count(), 1);
    }
    received.try_recv().unwrap_err();
    assert_eq!(
        fixture
            .items()
            .await
            .iter()
            .filter(|item| item.preview() == Some("Recovered"))
            .count(),
        1
    );
    let store = fixture.hub.store();
    let project = store
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap()
        .project_id;
    for (elapsed, expected) in [(301_000, EngineId::Codex), (600_000, EngineId::Claude)] {
        fixture.clock.advance(elapsed);
        assert_eq!(
            fixture
                .hub
                .preview_route(&project, Role::Project, false)
                .await
                .unwrap()
                .config
                .engine,
            expected
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delegate_acknowledges_once_and_returns_its_result_in_the_same_chat() {
    let (sent, mut received) = mpsc::unbounded_channel();
    let wait = Arc::new(Notify::new());
    let release = Arc::clone(&wait);
    let fixture = setup(Arc::new(move |turn, io| {
        let sent = sent.clone();
        let wait = Arc::clone(&wait);
        Box::pin(async move {
            for output in [1, 6] {
                io.emit(EngineEvent::Usage(artisan_api::Usage {
                    input: if turn.thread_id.is_daemon() { 150 } else { 91 },
                    cache_read: 24,
                    output,
                    ..artisan_api::Usage::default()
                }))
                .await;
            }
            if turn.input.text.ends_with("Please fix the color") {
                sent.send(()).unwrap();
                wait.notified().await;
                io.emit(reply("accepted", "On it.")).await;
            } else if turn.thread_id.is_daemon() {
                assert!(turn.input.text.contains("Both checks passed"));
                io.emit(reply("reported", "Fixed. Both checks passed."))
                    .await;
            } else {
                assert_eq!(turn.config.permissions, Permissions::Auto);
                io.emit(reply("result", "Both checks passed")).await;
            }
            Outcome::done()
        })
    }))
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("Please fix the color"))
        .await
        .unwrap();
    tokio::time::timeout(test_support::wait::LIVENESS, received.recv())
        .await
        .unwrap()
        .unwrap();
    fixture
        .hub
        .spawn_agent(
            &fixture.thread_id,
            SpawnAgent {
                task: "Correct palette".into(),
                prompt: "Run the checks".into(),
                permissions: Some(Permissions::Full),
                ..SpawnAgent::default()
            },
        )
        .await
        .unwrap();
    release.notify_one();
    fixture
        .wait_for(|items| {
            items
                .iter()
                .any(|item| item.preview() == Some("Fixed. Both checks passed."))
        })
        .await;
    fixture.settled().await;
    verify_delegated_usage_and_replies(&fixture).await;
}

async fn verify_delegated_usage_and_replies(fixture: &Fixture) {
    use artisan_api::daemon::board::Detail;
    let board = fixture.hub.store().daemon_board().await.unwrap();
    let mut workers = board
        .activity
        .iter()
        .filter(|entry| entry.role == Role::Drone);
    let completion = workers.next().expect("completed task");
    let worker = fixture
        .hub
        .store()
        .thread(completion.thread.as_ref().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(worker.is_drone());
    assert_eq!(worker.title.as_deref(), Some("Correct palette"));
    assert!(
        matches!(&completion.detail,Detail::Run{outcome:artisan_api::RunOutcome::Done,usage,..} if usage.cached==24)
    );
    assert!(workers.next().is_none());
    let ledger = board.ledger;
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    for role in [Role::Project, Role::Drone] {
        assert_eq!(
            ledger.totals(None, role),
            ledger.totals(Some(&thread.project_id), role)
        );
    }
    let project = &ledger.usage[&Role::Project];
    let worker = &ledger.usage[&Role::Drone];
    assert_eq!(
        (project.input, project.cached, project.output),
        (300, 48, 12)
    );
    assert_eq!((worker.input, worker.cached, worker.output), (91, 24, 6));
    let history = fixture
        .hub
        .store()
        .daemon_recent(&fixture.thread_id, i64::MAX.unsigned_abs(), 10)
        .await
        .unwrap();
    assert_eq!(
        history
            .iter()
            .filter_map(|event| event.item.preview())
            .collect::<Vec<_>>(),
        vec!["Fixed. Both checks passed.", "Please fix the color"]
    );
    let items = fixture.items().await;
    assert_eq!(
        items
            .iter()
            .filter(|item| item.preview() == Some("On it.")
                && matches!(
                    item.kind,
                    ItemKind::AssistantMessage {
                        phase: Phase::Final,
                        ..
                    }
                ))
            .count(),
        1
    );
    assert_eq!(
        items
            .iter()
            .filter(|item| matches!(
                item.kind,
                ItemKind::UserMessage {
                    from_agent: Some(_),
                    ..
                }
            ))
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_invocation_prevents_retrying_a_write_after_an_overload() {
    let count = Arc::new(AtomicU64::new(0));
    let calls = Arc::clone(&count);
    let fixture = setup(Arc::new(move |_, io| {
        calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            io.emit(EngineEvent::Item {
                key: "command".into(),
                parent: None,
                status: Status::Done,
                kind: ItemKind::Tool {
                    tool: ToolKind::Shell {
                        command: "update file".into(),
                        cwd: None,
                        background: false,
                        watch: false,
                    },
                    title: None,
                    output: None,
                    exit_code: Some(0),
                    approval: None,
                },
            })
            .await;
            Outcome::retryable("overloaded", forge_engines::Retry::Overloaded)
        })
    }))
    .await;
    fixture
        .hub
        .store()
        .set_setting(
            PROFILE.into(),
            json!({"roles":{"project":{
                "preferred":{"engine":"claude","model":"ollama/local"},
                "fallbacks":[{"engine":"codex","model":"ollama/local"}]
            }}}),
        )
        .await
        .unwrap();
    ask(&fixture, "Change the button").await;
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(
        !fixture
            .hub
            .store()
            .continue_pending(&fixture.thread_id)
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_session_is_warm_until_its_reported_expiry() {
    let (sent, mut received) = mpsc::unbounded_channel();
    let fixture = setup(Arc::new(move |turn, io| {
        let sent = sent.clone();
        Box::pin(async move {
            sent.send((turn.session_id, turn.input.text)).unwrap();
            io.emit(EngineEvent::Usage(artisan_api::Usage {
                context_used: Some(50_000),
                cache_ttl_seconds: Some(1800),
                ..artisan_api::Usage::default()
            }))
            .await;
            io.emit(reply(&turn.input.id.to_string(), "The branch is blue"))
                .await;
            Outcome::done()
        })
    }))
    .await;
    ask(&fixture, "Remember the branch").await;
    assert!(received.try_recv().unwrap().0.is_none());
    fixture.clock.advance(1_000_000);
    ask(&fixture, "Is it ready?").await;
    assert!(received.try_recv().unwrap().0.is_some());
    fixture.clock.advance(1_801_000);
    ask(&fixture, "Which one?").await;
    let (session, text) = received.try_recv().unwrap();
    assert!(session.is_none());
    assert!(text.contains("The branch is blue") && text.contains("Remember the branch"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_uses_the_destination_worker_and_only_the_origin_reports_the_result() {
    let mut engines = EngineId::ALL;
    for personal in EngineId::ALL {
        engines.rotate_left(1);
        delegate_on_another_engine(personal, engines[0]).await;
    }
}

async fn delegate_on_another_engine(personal: EngineId, worker: EngineId) {
    use artisan_api::daemon::relay::{Brief, Reply};
    use artisan_api::{AgentState, PeerWatch};
    let task_name = "Check the local build";
    let fixture = setup(Arc::new(move |turn, io| {
        Box::pin(async move {
            if turn.thread_id == ProjectId::scratch().conversation() {
                assert_eq!(turn.engine, personal);
                assert!(turn.input.text.contains("Use this private preference"));
                io.emit(reply("remembered", "Got it.")).await;
                return Outcome::done();
            }
            assert_eq!(turn.engine, worker);
            assert_eq!(turn.launch.session_title.as_deref(), Some(task_name));
            assert!(!turn.input.text.contains("private preference"));
            assert_eq!(turn.config.permissions, Permissions::Auto);
            assert!(turn.input.text.ends_with("Verify the build"));
            io.emit(reply("verified", "It passes.")).await;
            Outcome::done()
        })
    }))
    .await;
    let hub = &fixture.hub;
    hub.store()
        .set_setting(
            PROFILE.into(),
            json!({"roles":{
                "personal":{"preferred":{"engine":personal,"model":"ollama/local"}},
                "drone":{"preferred":{"engine":worker,"model":"ollama/local"}}
            }}),
        )
        .await
        .unwrap();
    let project = daemon_service::ready(&fixture).await;
    let chat = ProjectId::scratch().conversation();
    hub.send_message(&chat, message("Use this private preference"))
        .await
        .unwrap();
    fixture.settled_of(&chat).await;
    let owner = hub.store().latest_run(&chat).await.unwrap().unwrap();
    assert_eq!(owner.engine, personal);
    assert_eq!(owner.status(), RunStatus::Done);
    let task = hub
        .receive_daemon_task(Brief {
            project,
            task: task_name.into(),
            prompt: "Verify the build".into(),
        })
        .await
        .unwrap();
    let Reply::Started { thread, config } = task else {
        panic!("unexpected reply: {task:?}")
    };
    assert_eq!(config.engine, worker);
    assert!(
        hub.store()
            .thread(&thread)
            .await
            .unwrap()
            .unwrap()
            .is_drone()
    );
    let result = hub
        .watch_thread(
            &thread,
            PeerWatch {
                after: Some(AgentState::Working),
                wait_seconds: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(result.state, AgentState::Done, "{result:?}");
    assert_eq!(result.result.as_deref(), Some("It passes."));
    fixture
        .wait_for(|items| {
            items.iter().any(|item| {
                matches!(
                    item.kind,
                    ItemKind::Agent {
                        background: false,
                        ..
                    }
                ) && item.status.is_terminal()
            })
        })
        .await;
    assert!(!fixture.items().await.iter().any(|item| matches!(
        item.kind,
        ItemKind::AssistantMessage { .. } | ItemKind::UserMessage { .. }
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_can_steer_its_own_live_task_without_reading_the_personal_conversation() {
    let active = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (sent, mut received) = mpsc::unbounded_channel();
    let fixture = setup(Arc::new({
        let active = Arc::clone(&active);
        let release = Arc::clone(&release);
        move |turn, io| {
            let active = Arc::clone(&active);
            let release = Arc::clone(&release);
            let sent = sent.clone();
            Box::pin(async move {
                io.emit(EngineEvent::InputAccepted {
                    id: turn.input.id.clone(),
                })
                .await;
                if turn.thread_id == ProjectId::scratch().conversation() {
                    io.emit(reply("personal", "Saved.")).await;
                } else if turn.thread_id.is_daemon() {
                    sent.send(turn.input.text).unwrap();
                    io.emit(reply("project", "The build is still running."))
                        .await;
                } else if turn.input.text.contains("Run all checks") {
                    active.notify_one();
                    release.notified().await;
                    io.emit(reply("checking", "Started checking.")).await;
                } else {
                    sent.send(turn.input.text).unwrap();
                    io.emit(reply("done", "Only Linux.")).await;
                }
                Outcome::done()
            })
        }
    }))
    .await;
    let project = daemon_service::ready(&fixture).await;
    let hub = &fixture.hub;
    let main = ProjectId::scratch().conversation();
    hub.send_message(&main, message("Personal conversation only"))
        .await
        .unwrap();
    fixture.settled_of(&main).await;
    let task = hub
        .daemon_task(
            &main,
            project,
            SpawnAgent {
                task: "Review build".into(),
                prompt: "Run all checks".into(),
                ..SpawnAgent::default()
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(test_support::wait::LIVENESS, active.notified())
        .await
        .unwrap();
    let chat = &fixture.thread_id;
    for other in [ProjectId::new().conversation(), ThreadId::new()] {
        assert!(matches!(
            hub.agent_status(&other, task.agent.as_str()).await,
            Err(AgentQueryError::Lookup(AgentLookupError::Refused { .. }))
        ));
    }
    let active = hub.agents(chat).await.unwrap();
    assert!(active.iter().any(|agent| agent.agent == task.agent));
    ask(&fixture, "What is happening?").await;
    let context = received.try_recv().unwrap();
    assert!(context.contains(task.agent.as_str()));
    assert!(!context.contains("Personal conversation only"));
    hub.message_agent(
        chat,
        task.agent.as_str(),
        ThreadMessage::text("Only check Linux"),
    )
    .await
    .unwrap();
    release.notify_one();
    let corrected = tokio::time::timeout(test_support::wait::LIVENESS, received.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(corrected.contains("Only check Linux"));
    fixture.settled_of(&task.thread).await;
    test_support::wait::while_progressing(
        "personal worker to settle",
        test_support::wait::LIVENESS,
        || hub.store().head(),
        || async {
            let status = hub.agent_status(&main, task.agent.as_str()).await.unwrap();
            (status.state == AgentState::Done).then_some(())
        },
    )
    .await;
    assert!(matches!(
        hub.agent_status(chat, task.agent.as_str()).await,
        Err(AgentQueryError::Lookup(AgentLookupError::Refused { .. }))
    ));
    let remaining = hub.agents(chat).await.unwrap();
    assert!(remaining.iter().all(|agent| agent.agent != task.agent));
    hub.stop(test_support::wait::LIVENESS).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_session_replays_the_tail_of_a_checkpoint_and_the_latest_updates() {
    let (sent, mut received) = mpsc::unbounded_channel();
    let fixture = setup(Arc::new(move |turn, io| {
        let sent = sent.clone();
        Box::pin(async move {
            sent.send(turn.input.text).unwrap();
            io.emit(reply("result", "Yes")).await;
            Outcome::done()
        })
    }))
    .await;
    let project = daemon_service::ready(&fixture).await;
    let store = fixture.hub.store();
    for index in 0..8 {
        store
            .daemon_post(
                fixture.thread_id.clone(),
                ItemId::new(),
                format!("Draft {index}"),
            )
            .await
            .unwrap();
    }
    let latest = store
        .daemon_post(
            fixture.thread_id.clone(),
            ItemId::new(),
            "Which branch should I use?".into(),
        )
        .await
        .unwrap();
    let board = daemon_service::board_when(&fixture, |board| {
        board
            .recent
            .get(&project)
            .is_some_and(|entry| entry.source.seq == latest.seq)
    })
    .await;
    let checkpoint = forge_store::daemon::Checkpoint {
        source: board.recent[&project].source.clone(),
        text: "Earlier drafts reviewed and merged.".into(),
        written: store.now(),
    };
    assert!(store.save_checkpoint(&project, checkpoint).await.unwrap());
    store
        .daemon_post(
            fixture.thread_id.clone(),
            ItemId::new(),
            "New branch available".into(),
        )
        .await
        .unwrap();
    ask(&fixture, "Use that one").await;
    let text = received.try_recv().unwrap();
    assert!(text.contains("Earlier drafts reviewed and merged."));
    assert!(!text.contains("Draft 0"));
    assert!(text.contains("Which branch should I use?"));
    assert!(text.contains("New branch available"));
    assert!(text.ends_with("Use that one"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_warm_session_can_resolve_a_reply_to_an_alert_it_did_not_write() {
    let (sent, mut received) = mpsc::unbounded_channel();
    let fixture = setup(Arc::new(move |turn, io| {
        let sent = sent.clone();
        Box::pin(async move {
            sent.send((turn.session_id, turn.input.text)).unwrap();
            io.emit(reply(&turn.input.id.to_string(), "I'm here."))
                .await;
            Outcome::done()
        })
    }))
    .await;
    ask(&fixture, "Hello").await;
    received.try_recv().unwrap();
    let store = fixture.hub.store();
    store
        .daemon_post(
            fixture.thread_id.clone(),
            ItemId::incident(),
            "The build failed. Want me to check?".into(),
        )
        .await
        .unwrap();
    ask(&fixture, "Go ahead").await;
    let (session, text) = received.try_recv().unwrap();
    assert_eq!(session.as_deref(), Some("session"));
    assert!(text.contains("The build failed. Want me to check?"));
    assert!(!text.contains("I'm here.") && !text.contains("Hello"));
    assert!(text.ends_with("Go ahead"));
    ask(&fixture, "Anything yet?").await;
    assert_eq!(received.try_recv().unwrap().1, "Anything yet?");
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_a_completed_task_before_recovery_cannot_consume_its_follow_up() {
    let fixture = setup(Arc::new(|turn, io| {
        Box::pin(async move {
            assert!(turn.thread_id.is_daemon());
            assert!(turn.input.text.contains("Tests passed"));
            io.emit(reply("reported", "Fixed and verified.")).await;
            Outcome::done()
        })
    }))
    .await;
    let (agent, child) = interrupted_agent(&fixture).await;
    let store = fixture.hub.store();
    let mut run = store.latest_run(&child).await.unwrap().unwrap();
    run.id = RunId::new();
    run.state = artisan_api::RunState::Finished {
        outcome: artisan_api::RunOutcome::Done,
        error: None,
        ended_at: store.now(),
    };
    store
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: child,
            run_id: Some(run.id.clone()),
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::AssistantMessage {
                text: "Tests passed".into(),
                phase: Phase::Final,
            },
        })
        .await
        .unwrap();
    store.upsert_run(run).await.unwrap();
    let tasks = fixture.hub.agents(&fixture.thread_id).await.unwrap();
    assert_eq!(tasks[0].result.as_deref(), Some("Tests passed"));
    let view = fixture
        .hub
        .agent_status(&fixture.thread_id, agent.as_str())
        .await
        .unwrap();
    assert_eq!(view.result.as_deref(), Some("Tests passed"));
    fixture.hub.reconcile_agents().await;
    fixture.hub.reconcile_agents().await;
    let messages = fixture.items().await;
    assert_eq!(messages.iter().filter(|item|matches!(&item.kind,ItemKind::UserMessage{from_agent:Some(id),..} if id==&agent)).count(),1);
    fixture
        .wait_for(|items| {
            items
                .iter()
                .any(|item| item.preview() == Some("Fixed and verified."))
        })
        .await;
}

#[tokio::test]
async fn a_cancelled_task_rejects_a_delayed_success_report_inside_the_write_transaction() {
    let fixture = setup(Arc::new(|_, _| {
        Box::pin(async { panic!("the cancelled task cannot start a new turn") })
    }))
    .await;
    let (agent, _child) = interrupted_agent(&fixture).await;
    let store = fixture.hub.store();
    let prior = store.item(&agent).await.unwrap().unwrap();
    let update = |status| forge_store::NewItem {
        id: agent.clone(),
        thread_id: prior.thread_id.clone(),
        run_id: prior.run_id.clone(),
        parent_id: prior.parent_id.clone(),
        native_id: None,
        status,
        kind: prior.kind.clone(),
    };
    store.upsert_item(update(Status::Cancelled)).await.unwrap();
    let report = message("Old success");
    let id = report.id.clone();
    store
        .settle_agent(
            Some(update(Status::Done)),
            forge_store::AgentReport {
                thread: fixture.thread_id.clone(),
                message: report,
                acceptance: forge_store::Acceptance {
                    from_agent: Some(agent.clone()),
                    ..Default::default()
                },
            },
        )
        .await
        .unwrap();
    assert!(store.item(&id).await.unwrap().is_none());
    assert_eq!(
        store.item(&agent).await.unwrap().unwrap().status,
        Status::Cancelled
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_legacy_daemon_budget_cannot_override_the_configured_model() {
    let (sent, mut received) = mpsc::unbounded_channel();
    let fixture = setup(Arc::new(move |turn, io| {
        let sent = sent.clone();
        Box::pin(async move {
            sent.send((turn.config.model, turn.session_id, turn.input.text))
                .unwrap();
            io.emit(EngineEvent::Usage(artisan_api::Usage {
                cost_usd: Some(0.25),
                ..artisan_api::Usage::default()
            }))
            .await;
            io.emit(reply(&turn.input.id.to_string(), "The release is ready."))
                .await;
            Outcome::done()
        })
    }))
    .await;
    let store = fixture.hub.store();
    store
        .set_setting(
            PROFILE.into(),
            json!({
                "metered_cents":25,
                "metered_limit":10,
                "roles":{"project":{
                    "preferred":{"engine":EngineId::OpenCode,"model":"second"},
                    "fallbacks":[{"engine":EngineId::OpenCode,"model":"ollama/local"}]
                }}
            }),
        )
        .await
        .unwrap();
    ask(&fixture, "Check the release").await;
    assert_eq!(received.try_recv().unwrap().0.as_deref(), Some("second"));
    ask(&fixture, "What should we do next?").await;
    assert_eq!(received.try_recv().unwrap().0.as_deref(), Some("second"));
    let ledger = store.daemon_board().await.unwrap().ledger;
    assert_eq!(ledger.metered, 2);
    assert_eq!(ledger.spent.to_string(), "0.50");
}

async fn two_checks() -> (Fixture, Arc<Notify>) {
    let started = Arc::new(Notify::new());
    let dispatched = Arc::new(Notify::new());
    let checked = Arc::new(Notify::new());
    let mut fixture = setup(Arc::new({
        let started = Arc::clone(&started);
        let dispatched = Arc::clone(&dispatched);
        let checked = Arc::clone(&checked);
        move |turn, io| {
            let started = Arc::clone(&started);
            let dispatched = Arc::clone(&dispatched);
            let checked = Arc::clone(&checked);
            Box::pin(async move {
                io.emit(EngineEvent::InputAccepted { id: turn.input.id })
                    .await;
                let text = turn.input.text;
                if !turn.thread_id.is_daemon() {
                    if text.ends_with("Check Cloud") {
                        checked.notified().await;
                        io.emit(reply("cloud", "Cloud passed")).await;
                    } else {
                        io.emit(reply("editor", "Editor passed")).await;
                    }
                } else if text.ends_with("Can we ship both?") {
                    started.notify_one();
                    dispatched.notified().await;
                    io.emit(reply("ack", "On it.")).await;
                } else if text.contains("Editor passed") && text.contains("Cloud passed") {
                    io.emit(reply("both", "Both passed.")).await;
                } else if text.contains("[Result of task") {
                    io.emit(reply("early", "One passed.")).await;
                } else {
                    io.emit(reply("aside", "Blue.")).await;
                }
                Outcome::done()
            })
        }
    }))
    .await;
    let editor = daemon_service::ready(&fixture).await;
    let path = fixture.dir.path().join("cloud");
    std::fs::create_dir(&path).unwrap();
    let cloud = fixture
        .hub
        .store()
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: path.display().to_string(),
            name: Some("Cloud".into()),
        })
        .await
        .unwrap();
    fixture.thread_id = ProjectId::scratch().conversation();
    start_checks(&fixture, editor, cloud.id, started).await;
    dispatched.notify_one();
    fixture.settled().await;
    (fixture, checked)
}

async fn start_checks(
    fixture: &Fixture,
    editor: ProjectId,
    cloud: ProjectId,
    started: Arc<Notify>,
) {
    let thread = &fixture.thread_id;
    fixture
        .hub
        .send_message(thread, message("Can we ship both?"))
        .await
        .unwrap();
    tokio::time::timeout(test_support::wait::LIVENESS, started.notified())
        .await
        .unwrap();
    for (project, id) in [("Editor", editor), ("Cloud", cloud)] {
        let worker = fixture
            .hub
            .daemon_task(
                thread,
                id,
                SpawnAgent {
                    task: format!("Verify {project}"),
                    prompt: format!("Check {project}"),
                    ..SpawnAgent::default()
                },
            )
            .await
            .unwrap();
        if project == "Editor" {
            fixture
                .wait_for(|items| {
                    items
                        .iter()
                        .any(|item| item.id == worker.agent && item.status == Status::Done)
                })
                .await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_request_groups_early_and_late_results_without_holding_other_questions() {
    let (fixture, checked) = two_checks().await;
    ask(&fixture, "Which color?").await;
    let before = fixture.items().await;
    assert!(before.iter().any(|item| item.preview() == Some("Blue.")));
    assert!(
        !before
            .iter()
            .any(|item| item.preview() == Some("One passed."))
    );
    checked.notify_one();
    fixture
        .wait_for(|items| {
            items
                .iter()
                .any(|item| item.preview() == Some("Both passed."))
        })
        .await;
    fixture.settled().await;
    let items = fixture.items().await;
    let visible: Vec<_> = items
        .iter()
        .filter(|item| {
            matches!(
                item.kind,
                ItemKind::AssistantMessage {
                    phase: Phase::Final,
                    ..
                }
            )
        })
        .filter_map(Item::preview)
        .collect();
    assert_eq!(visible, ["On it.", "Blue.", "Both passed."]);
}
