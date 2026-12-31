use super::*;

async fn spawned_agent(fixture: &Fixture) -> (ThreadId, ItemId, ThreadId, Item) {
    described_agent(fixture, "Review the diff", false).await
}

pub(super) async fn described_agent(
    fixture: &Fixture,
    description: &str,
    background: bool,
) -> (ThreadId, ItemId, ThreadId, Item) {
    let store = fixture.hub.store();
    let parent = fixture.thread().await;
    let agent = ItemId::new();
    let child = ThreadId::new();
    let (_, _, prompt) = store
        .spawn_agent(
            forge_store::NewItem {
                id: agent.clone(),
                thread_id: parent.id.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: Status::Running,
                kind: ItemKind::Agent {
                    name: None,
                    description: description.to_owned().into(),
                    prompt: None,
                    agent_id: None,
                    context_used: None,
                    model: None,
                    background,
                    result: None,
                    label: None,
                    engine: Some(EngineId::Claude),
                    thread: Some(child.clone()),
                    machine: None,
                },
            },
            CreateThread {
                id: child.clone(),
                project_id: parent.project_id.clone(),
                config: parent.config.clone(),
                title: Some("Review the diff".into()),
                parent_thread_id: Some(parent.id.clone()),
                spawned_by: Some(agent.clone()),
            },
            message("review it"),
            forge_store::Acceptance::default(),
        )
        .await
        .unwrap();
    (parent.id, agent, child, prompt)
}

fn remote() -> RemoteAgent {
    RemoteAgent {
        machine: artisan_api::SenderMachine {
            id: "peer".into(),
            label: "Peer".into(),
        },
        thread: ThreadId::new(),
        task: "Review".into(),
        prompt: "Review the changes".into(),
        config: EngineConfig::new(EngineId::Claude),
        background: false,
    }
}

#[tokio::test]
async fn a_remote_agent_keeps_its_last_reply_until_the_peer_finishes_again() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let hub = &fixture.hub;
    let parent = &fixture.thread_id;
    let agent = hub
        .track_remote_agent(parent, remote())
        .await
        .unwrap()
        .agent;
    let previous = "a".repeat(artisan_api::INLINE_TEXT_BYTES + 1);
    for (state, reply, error, expected) in [
        (
            AgentState::Failed,
            previous.as_str(),
            Some("offline"),
            previous.as_str(),
        ),
        (AgentState::Working, "partial", None, previous.as_str()),
        (AgentState::Done, "recovered", None, "recovered"),
    ] {
        let before = hub.store().read_count();
        hub.remote_agent_moved(
            &agent,
            hub.observe_remote_agent(),
            artisan_api::PeerAgent {
                state,
                result: Some(reply.to_owned()),
                error: error.map(str::to_owned),
            },
            Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(hub.store().read_count() - before, 1);
        let status = hub.agent_status(parent, agent.as_str()).await.unwrap();
        assert_eq!(status.state, state);
        assert_eq!(status.error.as_deref(), error);
        assert_eq!(status.result.as_deref(), Some(expected));
    }
    hub.shutdown();
}

#[tokio::test]
async fn an_answered_remote_agent_does_not_go_back_to_asking_when_an_older_reading_arrives_late() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let hub = &fixture.hub;
    let parent = &fixture.thread_id;
    let agent = hub
        .track_remote_agent(parent, remote())
        .await
        .unwrap()
        .agent;
    let peer = |state| artisan_api::PeerAgent {
        state,
        result: None,
        error: None,
    };
    let question = artisan_api::AgentQuestion {
        id: ItemId::new(),
        blocking: true,
        questions: Vec::new(),
    };
    let asking = || async {
        !hub.agent_status(parent, agent.as_str())
            .await
            .unwrap()
            .questions
            .is_empty()
    };

    let first = hub.observe_remote_agent();
    let moved = hub
        .remote_agent_moved(
            &agent,
            first,
            peer(AgentState::WaitingForUser),
            vec![question.clone()],
        )
        .await
        .unwrap();
    assert_eq!(moved, RemoteMove::Applied);
    assert!(asking().await);

    let before_the_answer = hub.observe_remote_agent();
    let after_the_answer = hub.observe_remote_agent();
    hub.remote_agent_moved(
        &agent,
        after_the_answer,
        peer(AgentState::Working),
        Vec::new(),
    )
    .await
    .unwrap();
    let late = hub
        .remote_agent_moved(
            &agent,
            before_the_answer,
            peer(AgentState::WaitingForUser),
            vec![question],
        )
        .await
        .unwrap();
    assert_eq!(late, RemoteMove::Superseded);
    assert!(!asking().await);
    hub.shutdown();
}

#[tokio::test]
async fn a_remote_task_is_attached_only_to_a_still_running_parent_turn() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let hub = &fixture.hub;
    let store = hub.store();
    let parent = &fixture.thread_id;
    let mut run = store
        .upsert_run(artisan_api::Run {
            id: RunId::new(),
            thread_id: parent.clone(),
            engine: EngineId::Claude,
            config: None,
            model: None,
            input_cutoff: 0,
            state: artisan_api::RunState::Running,
            usage: artisan_api::Usage::default(),
            session_id: None,
            seq: 0,
            started_at: artisan_api::now(),
            continuation: None,
            seat: artisan_api::Seat::Primary,
        })
        .await
        .unwrap();
    let before = store.read_count();
    let first = hub.track_remote_agent(parent, remote()).await.unwrap();
    assert_eq!(store.read_count() - before, 1);
    let task = store.item(&first.agent).await.unwrap().unwrap();
    assert_eq!(task.run_id.as_ref(), Some(&run.id));

    run.state = artisan_api::RunState::Finished {
        outcome: artisan_api::RunOutcome::Done,
        error: None,
        ended_at: artisan_api::now(),
    };
    store.upsert_run(run).await.unwrap();
    let next = hub.track_remote_agent(parent, remote()).await.unwrap();
    assert!(
        store
            .item(&next.agent)
            .await
            .unwrap()
            .unwrap()
            .run_id
            .is_none()
    );
    hub.shutdown();
}

#[tokio::test]
async fn restarting_watches_only_active_remote_tasks_and_reconciles_local_children() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let (parent, agent, child, _) = spawned_agent(&fixture).await;
    let store = fixture.hub.store();
    let mut kind = store.item(&agent).await.unwrap().unwrap().kind;
    let peer = artisan_api::SenderMachine {
        id: "peer".into(),
        label: "Work \"mini\"".into(),
    };
    let remote = ThreadId::new();
    let ItemKind::Agent {
        thread, machine, ..
    } = &mut kind
    else {
        panic!("expected a local task");
    };
    *thread = Some(remote.clone());
    *machine = Some(peer.clone());
    let mut update = forge_store::NewItem {
        id: ItemId::new(),
        thread_id: parent,
        run_id: None,
        parent_id: None,
        native_id: None,
        status: Status::AwaitingUser,
        kind,
    };
    store.upsert_item(update.clone()).await.unwrap();
    assert_eq!(store.working_local_agents().await.unwrap(), [child]);
    assert_eq!(
        fixture.hub.watched_remote_agents().await.unwrap(),
        [WatchedAgent {
            agent: update.id.clone(),
            machine: peer,
            thread: remote,
            state: AgentState::WaitingForUser,
        }]
    );
    update.status = Status::Done;
    store.upsert_item(update).await.unwrap();
    assert!(
        fixture
            .hub
            .watched_remote_agents()
            .await
            .unwrap()
            .is_empty()
    );
    fixture.hub.shutdown();
}

#[tokio::test]
async fn an_agent_approval_reaches_its_parent_without_rereading_the_thread_or_run() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let (parent, agent, child, _) = spawned_agent(&fixture).await;
    let store = fixture.hub.store();
    let run = store
        .upsert_run(artisan_api::Run {
            id: RunId::new(),
            thread_id: child.clone(),
            engine: EngineId::Claude,
            config: None,
            model: None,
            input_cutoff: 0,
            state: artisan_api::RunState::Running,
            usage: artisan_api::Usage::default(),
            session_id: None,
            seq: 0,
            started_at: artisan_api::now(),
            continuation: None,
            seat: artisan_api::Seat::Primary,
        })
        .await
        .unwrap();
    store
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: child.clone(),
            run_id: Some(run.id),
            parent_id: None,
            native_id: None,
            status: Status::AwaitingUser,
            kind: ItemKind::Tool {
                tool: ToolKind::Other {
                    name: "message_thread".into(),
                    input: None,
                },
                title: None,
                output: None,
                exit_code: None,
                approval: Some(artisan_api::Approval {
                    request: ApprovalRequest::Action {
                        description: "Send a message".into(),
                    },
                    reason: None,
                    options: vec![Decision::AllowOnce],
                    decision: None,
                }),
            },
        })
        .await
        .unwrap();
    let before = store.read_count();
    fixture.hub.agent_attention(&child).await;
    assert_eq!(
        store.read_count() - before,
        2,
        "child, agent and waiting status share one reader; the requests take one more"
    );
    assert_eq!(
        store.item(&agent).await.unwrap().unwrap().status,
        Status::AwaitingUser
    );
    let before = store.read_count();
    let status = fixture
        .hub
        .agent_status(&parent, agent.as_str())
        .await
        .unwrap();
    assert_eq!(status.state, AgentState::WaitingForUser);
    assert_eq!(
        store.read_count() - before,
        3,
        "task, child context and requests"
    );
    let before = store.read_count();
    let peer = fixture
        .hub
        .watch_thread(
            &child,
            artisan_api::PeerWatch {
                after: Some(AgentState::Working),
                wait_seconds: 20,
            },
        )
        .await
        .unwrap();
    assert_eq!(peer.state, AgentState::WaitingForUser);
    assert_eq!(
        store.read_count() - before,
        1,
        "the approval comes with the thread"
    );
    fixture.hub.shutdown();
}

async fn assert_peer_replies(hub: &Hub, child: &ThreadId, expected: &str) {
    let store = hub.store();
    for after in [
        None,
        Some(AgentState::Working),
        Some(AgentState::WaitingForUser),
    ] {
        let reads = store.read_count();
        let watched = hub
            .watch_thread(
                child,
                artisan_api::PeerWatch {
                    after,
                    wait_seconds: 20,
                },
            )
            .await
            .unwrap();
        assert_eq!(watched.state, AgentState::Done);
        assert_eq!(watched.result.as_deref(), Some(expected));
        assert_eq!(
            store.read_count() - reads,
            2,
            "child context and the settled run with its reply"
        );
    }
}

#[tokio::test]
async fn reading_a_long_agent_reply_does_not_publish_it_again() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let (parent, agent, child, prompt) = spawned_agent(&fixture).await;
    let store = fixture.hub.store();
    let run = RunId::new();
    store
        .accept_inputs(
            child.clone(),
            run.clone(),
            vec![prompt.id],
            forge_store::Delivered::Initial,
        )
        .await
        .unwrap();
    let answer = |text: &str| forge_store::NewItem {
        id: ItemId::new(),
        thread_id: child.clone(),
        run_id: Some(run.clone()),
        parent_id: None,
        native_id: None,
        status: Status::Done,
        kind: ItemKind::AssistantMessage {
            text: text.into(),
            phase: Phase::Final,
        },
    };
    let first = "a".repeat(artisan_api::INLINE_TEXT_BYTES + 1);
    store.upsert_item(answer(&first)).await.unwrap();
    store
        .upsert_run(artisan_api::Run {
            id: run.clone(),
            thread_id: child.clone(),
            engine: EngineId::Claude,
            config: None,
            model: None,
            input_cutoff: prompt.seq,
            state: artisan_api::RunState::Finished {
                outcome: artisan_api::RunOutcome::Done,
                error: None,
                ended_at: artisan_api::now(),
            },
            usage: artisan_api::Usage::default(),
            session_id: None,
            seq: 0,
            started_at: artisan_api::now(),
            continuation: None,
            seat: artisan_api::Seat::Primary,
        })
        .await
        .unwrap();
    let status = fixture
        .hub
        .agent_status(&parent, agent.as_str())
        .await
        .unwrap();
    assert_eq!(status.state, AgentState::Done);
    assert_eq!(status.result.as_deref(), Some(first.as_str()));
    let before = store.commits();
    let listed = fixture.hub.agents(&parent).await.unwrap();
    assert_eq!(listed[0].result, status.result);
    let reads = store.read_count();
    let direct = fixture
        .hub
        .agent_status(&parent, agent.as_str())
        .await
        .unwrap();
    assert_eq!(direct.result, status.result);
    assert_eq!(
        store.read_count() - reads,
        3,
        "task, child context and the settled run with its reply"
    );
    assert_peer_replies(&fixture.hub, &child, &first).await;
    let waited = fixture
        .hub
        .wait_agents(&parent, &[agent.to_string()], false, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(waited[0].result, status.result);
    fixture.quiescent().await;
    assert_eq!(store.commits() - before, 0);
    let replacement = "b".repeat(first.len());
    store.upsert_item(answer(&replacement)).await.unwrap();
    assert_peer_replies(&fixture.hub, &child, &replacement).await;
    let listed = fixture.hub.agents(&parent).await.unwrap();
    assert_eq!(listed[0].result.as_deref(), Some(replacement.as_str()));
    let stored = store.item(&agent).await.unwrap().unwrap();
    let ItemKind::Agent {
        result: Some(result),
        ..
    } = stored.kind
    else {
        panic!("the parent lost the agent result")
    };
    assert_eq!(store.resolve_text(&result).await.unwrap(), replacement);
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_whose_run_failed_before_taking_its_prompt_reports_failed() {
    let fixture = fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let (parent, agent, child, prompt) = spawned_agent(&fixture).await;
    let store = fixture.hub.store();
    store
        .upsert_run(artisan_api::Run {
            config: None,
            id: RunId::new(),
            thread_id: child.clone(),
            engine: EngineId::Claude,
            model: None,
            input_cutoff: prompt.seq,
            state: artisan_api::RunState::Finished {
                outcome: artisan_api::RunOutcome::Failed,
                error: Some("the working directory is gone".into()),
                ended_at: artisan_api::now(),
            },
            usage: artisan_api::Usage::default(),
            session_id: None,
            seq: 0,
            started_at: artisan_api::now(),
            continuation: None,
            seat: artisan_api::Seat::Primary,
        })
        .await
        .unwrap();

    let status = fixture
        .hub
        .agent_status(&parent, agent.as_str())
        .await
        .unwrap();

    assert_eq!(status.state, AgentState::Failed);
    assert_eq!(
        status.error.as_deref(),
        Some("the working directory is gone")
    );
    store.request_continue(child.clone()).await.unwrap();
    let retry = fixture
        .hub
        .watch_thread(
            &child,
            artisan_api::PeerWatch {
                after: None,
                wait_seconds: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(retry.state, AgentState::Working);
    assert!(retry.error.is_none());
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_stopped_before_its_first_run_reports_cancelled_to_its_waiter() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let (parent, agent, child, _) = spawned_agent(&fixture).await;
    let waiting = {
        let hub = fixture.hub.clone();
        let parent = parent.clone();
        let agent = agent.to_string();
        tokio::spawn(async move {
            hub.wait_agents(&parent, &[agent], false, Duration::from_secs(600))
                .await
                .unwrap()
        })
    };
    test_support::wait::eventually(
        "the waiter to register",
        test_support::wait::LIVENESS,
        || async { fixture.hub.inner.agents.awaited(&agent) },
    )
    .await;

    fixture.hub.cancel(&child).await.unwrap();

    let agents = tokio::time::timeout(test_support::wait::LIVENESS, waiting)
        .await
        .expect("the waiter hears that the agent was stopped")
        .unwrap();
    assert_eq!(agents[0].state, AgentState::Cancelled);
    let status = fixture
        .hub
        .agent_status(&parent, agent.as_str())
        .await
        .unwrap();
    assert_eq!(status.state, AgentState::Cancelled);
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unlabelled_agent_with_a_long_task_is_listed_by_its_whole_task() {
    let fixture = fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let task = "Review every file in the diff. ".repeat(artisan_api::INLINE_TEXT_BYTES / 16);
    let (parent, agent, _, _) = described_agent(&fixture, &task, false).await;
    let disk =
        rusqlite::Connection::open(fixture.dir.path().join("forge").join("forge.sqlite3")).unwrap();
    disk.busy_timeout(test_support::wait::LIVENESS).unwrap();
    disk.execute(include_str!("forget_label.sql"), [agent.as_str()])
        .unwrap();

    let status = fixture
        .hub
        .agent_status(&parent, agent.as_str())
        .await
        .unwrap();

    assert_eq!(status.task, task);
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn hub_agents_batches_reads_independently_of_subagent_count() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let (parent, _, _, _) = spawned_agent(&fixture).await;
    let store = fixture.hub.store();

    let before_one = store.read_count();
    let one = fixture.hub.agents(&parent).await.unwrap();
    let reads_for_one = store.read_count() - before_one;
    assert_eq!(one.len(), 1);
    assert_eq!(
        reads_for_one, 1,
        "Hub::agents must batch reads into one Store::read call for 1 subagent"
    );

    for _ in 0..5 {
        spawned_agent(&fixture).await;
    }

    let before_six = store.read_count();
    let six = fixture.hub.agents(&parent).await.unwrap();
    let reads_for_six = store.read_count() - before_six;
    assert_eq!(six.len(), 6);
    assert_eq!(
        reads_for_six, 1,
        "Hub::agents must still use one Store::read call for 6 subagents"
    );
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_agents_batches_reads_ignores_unrelated_transitions_and_cleans_up_watchers() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let mut watched_ids = Vec::new();
    let mut watched_children = Vec::new();
    let mut parent = fixture.thread_id.clone();
    for _ in 0..4 {
        let (p, agent, child, _) = spawned_agent(&fixture).await;
        parent = p;
        watched_ids.push(agent);
        watched_children.push(child);
    }
    let mut unrelated = Vec::new();
    for _ in 0..5 {
        let (_, agent, child, _) = spawned_agent(&fixture).await;
        unrelated.push((agent, child));
    }

    let store = fixture.hub.store();
    let before_wait = store.read_count();
    let waiting = {
        let hub = fixture.hub.clone();
        let parent = parent.clone();
        let ids: Vec<String> = watched_ids.iter().map(ToString::to_string).collect();
        tokio::spawn(async move {
            hub.wait_agents(&parent, &ids, false, Duration::from_secs(600))
                .await
                .unwrap()
        })
    };

    test_support::wait::eventually(
        "all watched agents to register",
        test_support::wait::LIVENESS,
        || async {
            watched_ids
                .iter()
                .all(|id| fixture.hub.inner.agents.awaited(id))
        },
    )
    .await;

    tokio::time::sleep(Duration::from_millis(50)).await;
    let reads_after_initial = store.read_count() - before_wait;
    assert_eq!(
        reads_after_initial, 2,
        "wait_agents with 4 subagents must issue only 1 lookup + 1 batched snapshot read, got {reads_after_initial}"
    );
    assert!(
        fixture.hub.inner.agents.scoped_channel_count() > 0,
        "scoped watch channels should exist while waiting"
    );

    let reads_before_unrelated = store.read_count();
    for (agent, child) in &unrelated {
        fixture.hub.agent_moved(agent, Some(child));
        fixture.hub.agent_thread_moved(child);
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        store.read_count(),
        reads_before_unrelated,
        "unrelated agent transitions must trigger zero wakeups or Store::read calls"
    );

    fixture.hub.agents_moved();
    test_support::wait::eventually(
        "global wakeup to trigger one re-evaluation",
        test_support::wait::LIVENESS,
        || async { store.read_count() > reads_before_unrelated },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        store.read_count() - reads_before_unrelated,
        1,
        "global wakeup must trigger exactly one batched snapshot read"
    );

    for child in &watched_children {
        fixture.hub.cancel(child).await.unwrap();
    }
    let agents = tokio::time::timeout(test_support::wait::LIVENESS, waiting)
        .await
        .expect("wait_agents completes once watched agents settle")
        .unwrap();
    assert_eq!(agents.len(), 4);
    assert!(
        agents
            .iter()
            .all(|agent| agent.state == AgentState::Cancelled)
    );
    assert_eq!(
        fixture.hub.inner.agents.scoped_channel_count(),
        0,
        "scoped watch channels must be cleaned up when no waiters remain"
    );
    fixture.hub.shutdown();
}

#[tokio::test]
async fn a_peer_wait_ends_on_shutdown_even_when_the_thread_stays_idle() {
    let fixture = standby_fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let hub = &fixture.hub;
    let watch = hub.watch_thread(
        &fixture.thread_id,
        artisan_api::PeerWatch {
            after: Some(AgentState::Cancelled),
            wait_seconds: 20,
        },
    );
    let stop = async {
        test_support::wait::eventually(
            "the peer to subscribe to the idle thread",
            test_support::wait::LIVENESS,
            || async { hub.inner.agents.scoped_channel_count() == 1 },
        )
        .await;
        hub.shutdown();
    };
    let (seen, ()) = test_support::wait::within(
        "the peer to receive the idle state during shutdown",
        Duration::from_secs(5),
        async { tokio::join!(watch, stop) },
    )
    .await;
    assert_eq!(seen.unwrap().state, AgentState::Cancelled);
    assert_eq!(hub.inner.agents.scoped_channel_count(), 0);
}

#[tokio::test]
async fn a_peer_sees_an_ordinary_thread_start_and_finish() {
    let finish = Arc::new(Notify::new());
    let release = Arc::clone(&finish);
    let fixture = fixture(Arc::new(move |_, _| {
        let release = Arc::clone(&release);
        Box::pin(async move {
            release.notified().await;
            Outcome::done()
        })
    }))
    .await;
    let hub = &fixture.hub;
    let thread = &fixture.thread_id;
    let watch = hub.watch_thread(
        thread,
        artisan_api::PeerWatch {
            after: Some(AgentState::Cancelled),
            wait_seconds: 20,
        },
    );
    let send = async {
        test_support::wait::eventually(
            "the peer to watch the idle thread",
            test_support::wait::LIVENESS,
            || async { hub.inner.agents.scoped_channel_count() == 1 },
        )
        .await;
        hub.send_message(thread, message("Review the change"))
            .await
            .unwrap();
    };
    let (seen, ()) = tokio::join!(tokio::time::timeout(Duration::from_secs(12), watch), send);
    assert_eq!(seen.unwrap().unwrap().state, AgentState::Working);
    let watch = hub.watch_thread(
        thread,
        artisan_api::PeerWatch {
            after: Some(AgentState::Working),
            wait_seconds: 20,
        },
    );
    let (seen, ()) = tokio::join!(
        biased;
        tokio::time::timeout(Duration::from_secs(12), watch),
        async { finish.notify_one() }
    );
    assert_eq!(seen.unwrap().unwrap().state, AgentState::Done);
    fixture.settled().await;
}
