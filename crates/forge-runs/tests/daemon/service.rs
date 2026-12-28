use super::daemon_route::{setup, setup_with};
use super::*;
use artisan_api::daemon::board::{Board, Condition, Detail, Watch};
use artisan_api::daemon::{ENABLED, PROFILE};
use serde_json::json;
use test_support::wait::{LIVENESS, while_progressing};

pub(super) async fn board_when(
    fixture: &Fixture,
    condition: impl Fn(&Board) -> bool + Send + Sync,
) -> Board {
    let store = fixture.hub.store();
    while_progressing(
        "a change to Daemon activity",
        LIVENESS,
        || store.head(),
        || async {
            let board = store.daemon_board().await.unwrap();
            condition(&board).then_some(board)
        },
    )
    .await
}

pub(super) async fn ready(fixture: &Fixture) -> ProjectId {
    let store = fixture.hub.store();
    let enabled = store.daemon_activation(None).await.unwrap().unwrap().since;
    board_when(fixture, |board| board.activation == enabled).await;
    store
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap()
        .project_id
}

async fn dormant() -> Fixture {
    setup(Arc::new(|_, _| panic!("no requests expected"))).await
}

fn test_shell(command: &str, success: bool) -> ItemKind {
    ItemKind::Tool {
        tool: ToolKind::Shell {
            command: command.into(),
            cwd: None,
            background: false,
            watch: false,
        },
        title: None,
        output: None,
        exit_code: Some(i32::from(!success)),
        approval: None,
    }
}

async fn test_result(fixture: &Fixture, command: &str, success: bool) -> Item {
    let status = if success {
        Status::Done
    } else {
        Status::Failed
    };
    observe_tool(fixture, test_shell(command, success), status).await
}

async fn observe_tool(fixture: &Fixture, kind: ItemKind, status: Status) -> Item {
    fixture
        .hub
        .store()
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: fixture.thread_id.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status,
            kind,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn daemon_ignores_live_output_before_and_after_activation_but_observes_shell_results() {
    let fixture = fixture(Arc::new(|_, _| panic!("no requests expected"))).await;
    let store = fixture.hub.store();
    let stream = || {
        let unfiltered = store.subscribe();
        let target = LiveTarget::Shell {
            item_id: ItemId::new(),
        };
        let chunk = "x".repeat(4 * 1024);
        for n in 1..=64 {
            store.publish_live(Event::Live {
                thread_id: fixture.thread_id.clone(),
                target: target.clone(),
                text: chunk.clone(),
                append: true,
                coverage: artisan_api::LiveCoverage {
                    start: 0,
                    total: n * chunk.len() as u64,
                },
            });
        }
        assert_eq!(store.unread_live_bytes(), 64 * chunk.len());
        drop(unfiltered);
        assert_eq!(store.unread_live_bytes(), 0);
    };
    stream();
    store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    ready(&fixture).await;
    stream();
    let unrelated = test_result(&fixture, "rg test", false).await;
    let board = board_when(&fixture, |board| board.cursor >= unrelated.seq).await;
    assert!(board.pending.is_empty());
    let finished = test_result(&fixture, "cargo test", true).await;
    board_when(&fixture, |board| board.cursor >= finished.seq).await;
}

#[tokio::test]
async fn standby_skips_terminal_events_and_catches_up_on_activation() {
    let fixture = standby_fixture(Arc::new(|_, _| panic!("no requests expected"))).await;
    let store = fixture.hub.store();
    let pending = store.unread_events();
    for _ in 0..64 {
        store.publish_live(Event::ItemState {
            id: ItemId::new(),
            thread_id: fixture.thread_id.clone(),
            status: Status::Done,
            holds_the_turn: None,
        });
    }
    assert_eq!(store.unread_events(), pending);
    store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    let finished = test_result(&fixture, "cargo test", true).await;
    fixture.activate();
    fixture.hub.runtime_changed();
    board_when(&fixture, |board| board.cursor >= finished.seq).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn replay_keeps_cross_thread_test_order_and_advances_over_an_archived_tail() {
    let fixture = standby_fixture(Arc::new(|_, _| panic!("no requests expected"))).await;
    let store = fixture.hub.store();
    let original = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let recovery = ThreadId::new();
    let archived = ThreadId::new();
    for id in [&recovery, &archived] {
        store
            .create_thread(CreateThread {
                id: id.clone(),
                project_id: original.project_id.clone(),
                config: original.config.clone(),
                title: None,
                parent_thread_id: None,
                spawned_by: None,
            })
            .await
            .unwrap();
    }
    store
        .set_setting(PROFILE.into(), json!({"initiative":"proactive"}))
        .await
        .unwrap();
    store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    let passed = |thread_id| {
        store.upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: test_shell("cargo test", true),
        })
    };
    test_result(&fixture, "rg test", false).await;
    test_result(&fixture, "cargo test", false).await;
    passed(recovery).await.unwrap();
    let failed = test_result(&fixture, "cargo test", false).await;
    for _ in 0..63 {
        passed(archived.clone()).await.unwrap();
    }
    let last = passed(archived.clone()).await.unwrap();
    store
        .update_thread(
            &archived,
            artisan_api::UpdateThread {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    fixture.activate();
    fixture.hub.runtime_changed();
    let board = board_when(&fixture, |board| board.cursor >= last.seq).await;
    assert_eq!(board.pending.len(), 1);
    assert_eq!(board.pending[0].id, failed.id.test_incident());
}

#[tokio::test]
async fn existing_conversations_can_resume_with_a_damaged_creation_default() {
    let fixture = dormant().await;
    let project = ready(&fixture).await;
    let store = fixture.hub.store();
    store
        .set_setting(ENABLED.into(), false.into())
        .await
        .unwrap();
    store
        .set_setting("default_engine_config".into(), json!({"engine":"unknown"}))
        .await
        .unwrap();
    let activation = store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    let finished = test_result(&fixture, "cargo test", true).await;
    board_when(&fixture, |board| {
        board.activation == activation && board.cursor >= finished.seq
    })
    .await;
    assert_eq!(
        store
            .thread(&project.conversation())
            .await
            .unwrap()
            .unwrap()
            .project_id,
        project
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reminders_survive_mode_changes_and_old_failures_are_not_replayed() {
    let fixture = dormant().await;
    let project = ready(&fixture).await;
    let store = fixture.hub.store();
    let personal = store
        .thread(&ProjectId::scratch().conversation())
        .await
        .unwrap()
        .unwrap();
    assert!(personal.project_id.is_scratch());
    store
        .set_setting(ENABLED.into(), false.into())
        .await
        .unwrap();
    let id = ItemId::new();
    let key = id.clone();
    let at = store.now() + 600_000;
    store
        .update_daemon(move |board| {
            board.watches.insert(
                key,
                Watch {
                    project,
                    purpose: "Recheck the release".to_owned(),
                    condition: Condition::Reminder { at },
                },
            );
        })
        .await
        .unwrap();
    let old = test_result(&fixture, "cargo test", false).await;
    store
        .set_setting(PROFILE.into(), json!({"initiative":"cracked"}))
        .await
        .unwrap();
    fixture.clock.advance(660_000);
    store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    let done = board_when(&fixture, |board| {
        board.activation > old.seq && !board.watches.contains_key(&id)
    })
    .await;
    assert!(done.pending.is_empty() && done.ledger.roles.is_empty());
    let delivered = ItemId(format!("reminder-{id}"));
    assert_eq!(
        store.item(&delivered).await.unwrap().unwrap().thread_id,
        fixture.thread_id
    );
    fixture.hub.inner.daemon.notify_one();
    board_when(&fixture, |board| board.cursor > done.activation).await;
    assert_eq!(
        fixture
            .items()
            .await
            .iter()
            .filter(|item| item.id == delivered)
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn coalesces_failures_and_withdraws_recovered_tests_before_using_any_model() {
    let fixture = dormant().await;
    ready(&fixture).await;
    let store = fixture.hub.store();
    store
        .set_setting(PROFILE.into(), json!({"initiative":"proactive"}))
        .await
        .unwrap();
    test_result(&fixture, "git status", false).await;
    test_result(&fixture, "cargo test && rm -rf something", false).await;
    for invalid in [
        "RUSTC_WRAPPER=external cargo test",
        "CARGO_TARGET_DIR=target/../../outside cargo test",
        "CARGO_TARGET_DIR=target/integration npm test",
        "CARGO_TARGET_DIR=/tmp/target cargo test",
        "cargo test --config=other.toml",
    ] {
        test_result(&fixture, invalid, false).await;
    }
    test_result(&fixture, "npm test", false).await;
    let last = test_result(&fixture, "npm test", false).await;
    let board = board_when(&fixture, |board| board.cursor >= last.seq).await;
    assert_eq!(board.pending.len(), 1);
    let other = test_result(&fixture, "npm test -- another-suite", true).await;
    let still_failing = board_when(&fixture, |board| board.cursor >= other.seq).await;
    assert_eq!(still_failing.pending, board.pending);
    let passed = test_result(&fixture, "npm  test", true).await;
    let board = board_when(&fixture, |board| board.cursor >= passed.seq).await;
    assert!(board.pending.is_empty() && board.ledger.roles.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_projects_updates_the_brief_once_and_creates_a_scoped_checkpoint() {
    let mut engines = EngineId::ALL;
    for memory in EngineId::ALL {
        engines.rotate_left(1);
        update_project(memory, engines[0]).await;
    }
}

async fn update_project(memory: EngineId, summary: EngineId) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let fixture = setup_with(Arc::new(Asking {
        run: Arc::new(|_, _| panic!("unexpected foreground work")),
        side: Arc::new(move |turn| {
            assert!(turn.launch.mcp_servers.is_empty() && turn.session_id.is_none());
            if turn.input.text.contains("Home briefing") {
                assert_eq!(turn.engine, summary);
                assert!(!turn.input.text.contains("Write notes in French"));
                r#"[{"source":0,"text":"The editor build passed."}]"#.to_owned()
            } else {
                assert_eq!(turn.engine, memory);
                assert!(turn.input.text.contains("Write notes in French"));
                assert!(turn.input.text.contains("New messages"));
                "Build verified on Linux.".to_owned()
            }
        }),
        asked: Arc::clone(&asked),
    }))
    .await;
    let project = ready(&fixture).await;
    let store = fixture.hub.store();
    store.set_setting(PROFILE.into(), json!({"roles":{
        "summary":{"preferred":{"engine":summary,"model":"ollama/local"}},
        "memory":{"preferred":{"engine":memory,"model":"ollama/local"},"instructions":"Write notes in French"}
    }})).await.unwrap();
    for text in ["Earlier status".to_owned(), "Build passed. ".repeat(170)] {
        store
            .daemon_post(fixture.thread_id.clone(), ItemId::new(), text)
            .await
            .unwrap();
    }
    board_when(&fixture, |board| {
        board
            .recent
            .get(&project)
            .is_some_and(|entry| entry.text.contains("Build passed."))
    })
    .await;
    assert!(asked.lock().unwrap().is_empty());
    fixture.clock.advance(310_000);
    fixture.hub.inner.daemon.notify_one();
    let board = board_when(&fixture, |board| {
        board.briefing.is_some() && board.memory_due.is_empty()
    })
    .await;
    assert_eq!(board.home()[0].text, "The editor build passed.");
    assert_eq!(
        store.checkpoint(&project).await.unwrap().unwrap().text,
        "Build verified on Linux."
    );
    assert_eq!(asked.lock().unwrap().len(), 2);
    store
        .daemon_post(
            fixture.thread_id.clone(),
            ItemId::new(),
            "A new failure.".into(),
        )
        .await
        .unwrap();
    let updated = board_when(&fixture, |board| board.summary_due.is_some()).await;
    assert_eq!(updated.home()[0].text, "A new failure.");
    assert_eq!(asked.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn passive_respects_an_explicit_test_watch_without_a_classifier_or_worker() {
    let fixture = dormant().await;
    let project = ready(&fixture).await;
    let store = fixture.hub.store();
    let ignored = test_result(&fixture, "cargo test", false).await;
    let board = board_when(&fixture, |board| board.cursor >= ignored.seq).await;
    assert!(board.pending.is_empty());
    store
        .update_daemon(move |board| {
            board.watches.insert(
                ItemId::new(),
                Watch {
                    project,
                    condition: Condition::Tests,
                    purpose: "Tests".into(),
                },
            );
        })
        .await
        .unwrap();
    test_result(&fixture, "cargo test", false).await;
    let waiting = board_when(&fixture, |board| !board.pending.is_empty()).await;
    fixture.clock.advance(60_000);
    fixture.hub.inner.daemon.notify_one();
    let delivered = board_when(&fixture, |board| board.pending.is_empty()).await;
    assert!(delivered.ledger.roles.is_empty());
    let item = store.item(&waiting.pending[0].id).await.unwrap().unwrap();
    assert!(matches!(item.kind, ItemKind::AssistantMessage { .. }));
    let repeat = test_result(&fixture, "cargo test", false).await;
    let board = board_when(&fixture, |board| board.cursor >= repeat.seq).await;
    assert!(board.pending.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cracked_spawns_one_restricted_repair_for_a_clean_revision_and_reports_back() {
    let report = repair_with(
        "cargo test --locked -p editor-core",
        &[("cargo test --locked -p editor-core", true)],
    )
    .await;
    assert!(report.contains("Fixed and verified"), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cracked_preserves_the_cargo_target_directory_and_test_options_when_verifying_repairs() {
    const NEXTEST: &str = "CARGO_TARGET_DIR=target/integration cargo nextest run -p editor-core";
    const CARGO: &str = "CARGO_TARGET_DIR=target/integration cargo test --locked --message-format=short --lib -- --test-threads=3";
    for (command, checks) in [(NEXTEST, &[(NEXTEST, true)]), (CARGO, &[(CARGO, true)])] {
        let report = repair_with(command, checks).await;
        assert!(report.contains("Fixed and verified"), "{report}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_cannot_claim_success_for_a_different_test_or_a_failed_rerun() {
    let different = repair_with("cargo test", &[("cargo test parser", true)]).await;
    assert!(!different.contains("Fixed and verified"), "{different}");
    let failed = repair_with("cargo test", &[("cargo test", true), ("cargo test", false)]).await;
    assert!(failed.contains("still fails"), "{failed}");
}

fn clean_repository(fixture: &Fixture) {
    let root = fixture.dir.path();
    let git = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "core.hooksPath=",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.status);
    };
    git(&["init", "-q"]);
    std::fs::write(root.join(".gitignore"), "*\n").unwrap();
    git(&["commit", "--no-gpg-sign", "--allow-empty", "-m", "initial"]);
}

async fn repair_with(failure: &str, checks: &'static [(&'static str, bool)]) -> String {
    use artisan_api::daemon::relay::{Brief, Declined, Reply};
    let (tx, mut turns) = mpsc::unbounded_channel();
    let finish = Arc::new(Notify::new());
    let hold = Arc::clone(&finish);
    let fixture = setup(Arc::new(move |turn, io| {
        let tx = tx.clone();
        let hold = Arc::clone(&hold);
        Box::pin(async move {
            tx.send(turn).unwrap();
            hold.notified().await;
            for (index, &(command, success)) in checks.iter().enumerate() {
                io.emit(EngineEvent::Item {
                    key: format!("check-{index}"),
                    parent: None,
                    status: if success {
                        Status::Done
                    } else {
                        Status::Failed
                    },
                    kind: test_shell(command, success),
                })
                .await;
            }
            io.emit(reply("repair", "Fixed and verified")).await;
            Outcome::done()
        })
    }))
    .await;
    let project = ready(&fixture).await;
    clean_repository(&fixture);
    let store = fixture.hub.store();
    store
        .set_setting(PROFILE.into(), json!({"initiative":"cracked"}))
        .await
        .unwrap();
    test_result(&fixture, failure, false).await;
    let board = board_when(&fixture, |board| !board.pending.is_empty()).await;
    fixture.clock.advance(60_000);
    fixture.hub.inner.daemon.notify_one();
    board_when(&fixture, |board| board.pending.is_empty()).await;
    let worker = tokio::time::timeout(LIVENESS, turns.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(worker.config.permissions, Permissions::Auto);
    assert!(worker.launch.gateway_mcp.is_empty() && worker.launch.mcp_servers.is_empty());
    assert!(worker.input.text.contains(failure));
    let simultaneous = fixture
        .hub
        .receive_daemon_task(Brief {
            project,
            task: "Change tests".into(),
            prompt: "Replace the failing test".into(),
        })
        .await
        .unwrap();
    finish.notify_one();
    assert!(
        matches!(
            simultaneous,
            Reply::Refused {
                reason: Declined::AtCapacity
            }
        ),
        "{simultaneous:?}"
    );
    let report = board_when(&fixture, |board| {
        board.recent.values().any(|entry| {
            entry.source.item.announcement()
                == Some(artisan_api::daemon::board::Announcement::Incident)
        })
    })
    .await;
    let item = store.item(&board.pending[0].id).await.unwrap().unwrap();
    assert!(matches!(item.kind, ItemKind::Agent { .. }));
    let ledger = store.daemon_board().await.unwrap().ledger;
    assert_eq!(ledger.background, 1);
    assert_eq!(ledger.roles.len(), 1);
    turns.try_recv().unwrap_err();
    assert!(report.pending.is_empty());
    report.home()[0].text.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn proactive_classifies_a_burst_once_in_a_read_only_query_then_asks_before_repair() {
    for engine in EngineId::ALL {
        triage_burst(engine).await;
    }
}

async fn triage_burst(engine: EngineId) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let fixture = setup_with(Arc::new(Asking {
        run: Arc::new(|_, _| panic!("a repair needs the user's agreement")),
        side: Arc::new(move |turn| {
            assert!(turn.launch.gateway_mcp.is_empty() && turn.session_id.is_none());
            assert_eq!(turn.engine, engine);
            assert!(!turn.input.text.contains("private user data"));
            if turn.input.text.contains("ERR_ASSERTION") {
                "ALERT Node expected equal values.".to_owned()
            } else {
                "ALERT".to_owned()
            }
        }),
        asked: Arc::clone(&asked),
    }))
    .await;
    ready(&fixture).await;
    let store = fixture.hub.store();
    store
        .set_setting(
            PROFILE.into(),
            json!({"initiative":"proactive","roles":{
                "stimuli":{"preferred":{"engine":engine,"model":"ollama/local"}}
            }}),
        )
        .await
        .unwrap();
    let mut failure = test_shell("npm test", false);
    let ItemKind::Tool { output, .. } = &mut failure else {
        panic!("expected a shell tool");
    };
    *output = Some(artisan_api::Output::from_text(
        "private user data\nAssertionError [ERR_ASSERTION]: Expected values to be strictly equal\nprivate user data",
    ));
    for _ in 0..4 {
        observe_tool(&fixture, failure.clone(), Status::Done).await;
    }
    let last = observe_tool(&fixture, failure, Status::Done).await;
    let board = board_when(&fixture, |board| board.cursor >= last.seq).await;
    assert_eq!(board.pending.len(), 1);
    fixture.clock.advance(60_000);
    fixture.hub.inner.daemon.notify_one();
    board_when(&fixture, |board| board.pending.is_empty()).await;
    assert_eq!(asked.lock().unwrap().len(), 1);
    let response = store.item(&board.pending[0].id).await.unwrap().unwrap();
    let ItemKind::AssistantMessage { text, .. } = response.kind else {
        panic!("expected an offer to help");
    };
    let offer = store.resolve_text(&text).await.unwrap();
    assert!(offer.contains("Node expected equal values."), "{offer}");
    assert!(offer.ends_with('?'));
}

#[tokio::test(flavor = "multi_thread")]
async fn answering_while_home_is_being_written_withdraws_the_question_and_cancels_stale_work() {
    struct InFlight {
        entered: Arc<Notify>,
        cancelled: Arc<Notify>,
    }

    impl Harness for InFlight {
        fn run(&self, turn: Turn, io: RunIo) -> BoxFuture<'static, Outcome> {
            Box::pin(async move {
                io.emit(EngineEvent::InputAccepted { id: turn.input.id })
                    .await;
                io.emit(reply("saved", "Blue it is.")).await;
                Outcome::done()
            })
        }

        fn maintenance(
            &self,
            turn: Turn,
            cancel: CancellationToken,
        ) -> BoxFuture<'static, Result<forge_engines::SideReply, forge_engines::SideQueryError>>
        {
            let entered = Arc::clone(&self.entered);
            let cancelled = Arc::clone(&self.cancelled);
            Box::pin(async move {
                assert!(turn.input.text.contains("Blue or green?"));
                entered.notify_one();
                cancel.cancelled().await;
                cancelled.notify_one();
                Ok(forge_engines::SideReply {
                    text: r#"[{"source":0,"text":"Choose a color."}]"#.into(),
                    ..Default::default()
                })
            })
        }
    }

    let entered = Arc::new(Notify::new());
    let cancelled = Arc::new(Notify::new());
    let fixture = setup_with(Arc::new(InFlight {
        entered: Arc::clone(&entered),
        cancelled: Arc::clone(&cancelled),
    }))
    .await;
    let project = ready(&fixture).await;
    let store = fixture.hub.store();
    store
        .daemon_post(
            fixture.thread_id.clone(),
            ItemId::new(),
            "Blue or green?".into(),
        )
        .await
        .unwrap();
    board_when(&fixture, |board| board.summary_due.is_some()).await;
    fixture.clock.advance(310_000);
    fixture.hub.inner.daemon.notify_one();
    tokio::time::timeout(LIVENESS, entered.notified())
        .await
        .unwrap();
    fixture
        .hub
        .send_message(&fixture.thread_id, message("Blue"))
        .await
        .unwrap();
    assert!(
        store
            .daemon_board()
            .await
            .unwrap()
            .home()
            .iter()
            .all(|entry| !entry.text.contains("green"))
    );
    tokio::time::timeout(LIVENESS, cancelled.notified())
        .await
        .unwrap();
    let board = board_when(&fixture, |board| {
        board
            .recent
            .get(&project)
            .is_some_and(|entry| entry.text == "Blue it is.")
            && board.activity.iter().any(|entry| {
                entry.role == artisan_api::daemon::Role::Summary
                    && matches!(
                        entry.detail,
                        Detail::Run {
                            outcome: artisan_api::RunOutcome::Cancelled,
                            ..
                        }
                    )
            })
    })
    .await;
    assert_eq!(board.home().len(), 1);
    assert_eq!(board.home()[0].text, "Blue it is.");
    assert!(
        board
            .activity
            .iter()
            .all(|entry| matches!(entry.detail, Detail::Run { .. }))
    );
}

struct BackgroundQuery {
    entered: Arc<Notify>,
    ready: Arc<Notify>,
}
impl Harness for BackgroundQuery {
    fn run(&self, turn: Turn, io: RunIo) -> BoxFuture<'static, Outcome> {
        Box::pin(async move {
            assert_eq!(turn.thread_id, ProjectId::scratch().conversation());
            io.emit(EngineEvent::InputAccepted { id: turn.input.id })
                .await;
            io.emit(reply("personal", "Sure.")).await;
            Outcome::done()
        })
    }

    fn maintenance(
        &self,
        turn: Turn,
        _cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<forge_engines::SideReply, forge_engines::SideQueryError>> {
        let entered = Arc::clone(&self.entered);
        let ready = Arc::clone(&self.ready);
        Box::pin(async move {
            entered.notify_one();
            ready.notified().await;
            Ok(forge_engines::SideReply {
                text: if turn.input.text.contains("Home briefing") {
                    r#"[{"source":0,"text":"Changes ready."}]"#.into()
                } else {
                    "ALERT".into()
                },
                ..Default::default()
            })
        })
    }
}
#[tokio::test(flavor = "multi_thread")]
async fn passing_again_during_triage_suppresses_the_stale_alert() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let fixture = setup_with(Arc::new(BackgroundQuery {
        entered: Arc::clone(&entered),
        ready: Arc::clone(&release),
    }))
    .await;
    ready(&fixture).await;
    let store = fixture.hub.store();
    store
        .set_setting(PROFILE.into(), json!({"initiative":"proactive"}))
        .await
        .unwrap();
    let command = "cargo test -p editor-core";
    let failed = test_result(&fixture, command, false).await;
    let board = board_when(&fixture, |board| board.cursor >= failed.seq).await;
    assert_eq!(board.pending.len(), 1);
    fixture.clock.advance(60_000);
    fixture.hub.inner.daemon.notify_one();
    tokio::time::timeout(LIVENESS, entered.notified())
        .await
        .unwrap();
    let passed = test_result(&fixture, command, true).await;
    release.notify_one();
    board_when(&fixture, |board| {
        board.cursor >= passed.seq && board.pending.is_empty()
    })
    .await;
    assert!(store.item(&board.pending[0].id).await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn unrelated_private_messages_do_not_restart_a_project_briefing() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let fixture = setup_with(Arc::new(BackgroundQuery {
        entered: Arc::clone(&entered),
        ready: Arc::clone(&release),
    }))
    .await;
    ready(&fixture).await;
    let store = fixture.hub.store();
    store
        .daemon_post(
            fixture.thread_id.clone(),
            ItemId::new(),
            "The changes are ready for review.".into(),
        )
        .await
        .unwrap();
    board_when(&fixture, |board| board.summary_due.is_some()).await;
    fixture.clock.advance(310_000);
    fixture.hub.inner.daemon.notify_one();
    tokio::time::timeout(LIVENESS, entered.notified())
        .await
        .unwrap();
    fixture
        .hub
        .send_message(
            &ProjectId::scratch().conversation(),
            message("A private question"),
        )
        .await
        .unwrap();
    release.notify_one();
    let board = board_when(&fixture, |board| {
        board.briefing.is_some() || board.ledger.background > 1
    })
    .await;
    assert_eq!(board.ledger.background, 1);
    assert_eq!(board.home()[0].text, "Changes ready.");
}

struct BriefingProvider {
    calls: mpsc::UnboundedSender<EngineId>,
    retry: Option<forge_engines::Retry>,
}

impl Harness for BriefingProvider {
    fn run(&self, _: Turn, _: RunIo) -> BoxFuture<'static, Outcome> {
        panic!("a briefing cannot use an interactive engine")
    }

    fn maintenance(
        &self,
        turn: Turn,
        _: CancellationToken,
    ) -> BoxFuture<'static, Result<forge_engines::SideReply, forge_engines::SideQueryError>> {
        let retry = self.retry;
        self.calls.send(turn.engine).unwrap();
        Box::pin(async move {
            assert!(turn.input.text.contains("Home briefing"));
            match turn.engine {
                EngineId::Codex => Err(forge_engines::SideQueryError::Codex {
                    thread: turn.thread_id,
                    source: Box::new(forge_engines::codex::SideQueryError::Failed {
                        fork: "summary".into(),
                        message: "Unavailable".into(),
                        retry,
                    }),
                }),
                EngineId::Claude => Ok(forge_engines::SideReply {
                    text: r#"[{"source":0,"text":"Ready for review."}]"#.into(),
                    usage: forge_engines::SideUsage {
                        cost: None,
                        input: 160,
                        cached_input: 131,
                        output: 12,
                    },
                }),
                EngineId::OpenCode | EngineId::Antigravity => {
                    panic!("only an approved backup is eligible")
                }
            }
        })
    }
}

async fn rejected_summary(
    retry: Option<forge_engines::Retry>,
    allow_fallback: bool,
) -> (Board, Vec<EngineId>) {
    let (calls, mut seen) = mpsc::unbounded_channel();
    let fixture = setup_with(Arc::new(BriefingProvider { calls, retry })).await;
    ready(&fixture).await;
    let store = fixture.hub.store();
    store.set_setting(PROFILE.into(),json!({
        "roles":{"summary":{

            "preferred":{"engine":"codex","model":"ollama/local"},
            "fallbacks":if allow_fallback {json!([{"engine":"codex","model":"second"},{"engine":"claude","model":"ollama/local"}])}else{json!([])}
        }}
    })).await.unwrap();
    store
        .daemon_post(
            fixture.thread_id.clone(),
            ItemId::new(),
            "Changes ready for review.".into(),
        )
        .await
        .unwrap();
    board_when(&fixture, |board| board.summary_due.is_some()).await;
    fixture.clock.advance(310_000);
    fixture.hub.inner.daemon.notify_one();
    let now = store.now();
    let board = board_when(&fixture, |board| {
        board.briefing.is_some() || board.summary_due.is_some_and(|at| at > now)
    })
    .await;
    let mut calls = Vec::new();
    while let Ok(engine) = seen.try_recv() {
        calls.push(engine);
    }
    (board, calls)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_briefing_uses_an_approved_backup_once_and_skips_models_on_the_rejected_account() {
    let (board, calls) = rejected_summary(
        Some(forge_engines::Retry::UsageLimit { resets_at: None }),
        true,
    )
    .await;
    assert_eq!(calls, [EngineId::Codex, EngineId::Claude]);
    assert_eq!(board.home().len(), 1);
    assert_eq!(board.home()[0].text, "Ready for review.");
    assert_eq!(board.resting.len(), 1);
    assert_eq!(board.ledger.background, 2);
    assert_eq!(
        board.ledger.usage[&artisan_api::daemon::Role::Summary].cached,
        131
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_non_retryable_failure_or_disabled_fallback_leaves_the_source_visible() {
    for (retry, enabled) in [
        (None, true),
        (Some(forge_engines::Retry::Overloaded), false),
    ] {
        let (board, calls) = rejected_summary(retry, enabled).await;
        assert_eq!(calls, [EngineId::Codex]);
        assert_eq!(board.ledger.background, 1);
        assert!(board.briefing.is_none());
        assert_eq!(board.home()[0].text, "Changes ready for review.");
        assert_eq!(board.cooling.len(), usize::from(retry.is_some()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_reminder_arrives_while_the_summary_model_is_still_thinking() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let fixture = setup_with(Arc::new(BackgroundQuery {
        entered: Arc::clone(&entered),
        ready: Arc::clone(&release),
    }))
    .await;
    let project = ready(&fixture).await;
    let store = fixture.hub.store();
    store
        .daemon_post(
            fixture.thread_id.clone(),
            ItemId::new(),
            "Ready to review".into(),
        )
        .await
        .unwrap();
    board_when(&fixture, |board| board.summary_due.is_some()).await;
    fixture.clock.advance(310_000);
    fixture.hub.inner.daemon.notify_one();
    tokio::time::timeout(LIVENESS, entered.notified())
        .await
        .unwrap();
    let id = ItemId::new();
    let key = id.clone();
    let at = store.now();
    store
        .update_daemon(move |board| {
            board.watches.insert(
                key,
                Watch {
                    project,
                    purpose: "Review the release".into(),
                    condition: Condition::Reminder { at },
                },
            );
        })
        .await
        .unwrap();
    let delivered = board_when(&fixture, |board| !board.watches.contains_key(&id)).await;
    assert!(delivered.briefing.is_none());
    assert_eq!(delivered.ledger.background, 1);
    let message = ItemId(format!("reminder-{id}"));
    assert_eq!(
        store.item(&message).await.unwrap().unwrap().thread_id,
        fixture.thread_id
    );
    release.notify_one();
    let latest = board_when(&fixture, |board| {
        board
            .recent
            .values()
            .any(|entry| entry.source.item == message)
    })
    .await;
    assert_eq!(latest.home()[0].source.item, message);
    fixture.hub.stop(LIVENESS).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn forgetting_during_a_turn_excludes_its_late_answer_from_home_and_the_next_model() {
    use forge_store::memories::{MemoryKind, MemoryScope, NewMemory};
    let (sent, mut turns) = mpsc::unbounded_channel();
    let release = Arc::new(Notify::new());
    let gate = Arc::clone(&release);
    let fixture = setup(Arc::new(move |turn, io| {
        let sent = sent.clone();
        let gate = Arc::clone(&gate);
        Box::pin(async move {
            let key = turn.input.id.to_string();
            sent.send((turn.session_id, turn.input.text)).unwrap();
            gate.notified().await;
            io.emit(reply(&key, "Vermilion was chosen.")).await;
            Outcome::done()
        })
    }))
    .await;
    let project = ready(&fixture).await;
    let store = fixture.hub.store();
    let scope = MemoryScope::Project(project.clone());
    let memory = NewMemory::new(
        scope.clone(),
        "palette",
        MemoryKind::Project,
        "Color",
        "Vermilion",
    )
    .unwrap();
    let name = memory.entry().name.clone();
    store.remember(memory).await.unwrap();
    fixture
        .hub
        .send_message(&fixture.thread_id, message("Which palette?"))
        .await
        .unwrap();
    tokio::time::timeout(LIVENESS, turns.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(store.forget(&scope, &name).await.unwrap());
    release.notify_one();
    fixture.settled().await;
    let reply = fixture
        .items()
        .await
        .into_iter()
        .find(|item| matches!(item.kind, ItemKind::AssistantMessage { .. }))
        .unwrap();
    let board = board_when(&fixture, |board| board.cursor >= reply.seq).await;
    assert!(!board.recent.contains_key(&project));
    release.notify_one();
    fixture
        .hub
        .send_message(&fixture.thread_id, message("New topic"))
        .await
        .unwrap();
    fixture.settled().await;
    let (session, text) = turns.try_recv().unwrap();
    assert!(session.is_none());
    assert!(!text.contains("Vermilion") && !text.contains("Which palette?"));
    assert!(text.ends_with("New topic"));
}

#[tokio::test(flavor = "multi_thread")]
async fn cracked_asks_before_reproducing_custom_configuration_or_work_in_a_different_checkout() {
    let fixture = dormant().await;
    let project = ready(&fixture).await;
    clean_repository(&fixture);
    let store = fixture.hub.store();
    store
        .set_setting(PROFILE.into(), json!({"initiative":"cracked"}))
        .await
        .unwrap();
    let first = test_result(&fixture, "cargo test --config custom.toml", false).await;
    let outside = tempfile::tempdir().unwrap();
    let mut kind = test_shell("cargo test", false);
    if let ItemKind::Tool {
        tool: ToolKind::Shell { cwd, .. },
        ..
    } = &mut kind
    {
        *cwd = Some(outside.path().display().to_string());
    }
    let second = store
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: fixture.thread_id.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Failed,
            kind,
        })
        .await
        .unwrap();
    board_when(&fixture, |board| board.pending.len() == 2).await;
    fixture.clock.advance(60_000);
    fixture.hub.inner.daemon.notify_one();
    let board = board_when(&fixture, |board| board.pending.is_empty()).await;
    assert_eq!(board.ledger.background, 0);
    for item in [first, second] {
        let report = store.item(&item.id.test_incident()).await.unwrap().unwrap();
        assert_eq!(report.thread_id, project.conversation());
        assert!(
            report
                .preview()
                .unwrap()
                .contains("Want me to take a look?")
        );
    }
}
