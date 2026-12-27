use super::*;

async fn background_agent(fixture: &Fixture, parent: &artisan_api::Thread) -> (ItemId, ThreadId) {
    let store = fixture.hub.store();
    let agent = ItemId::new();
    let child = ThreadId::new();
    store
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
                    description: "Review the diff".into(),
                    prompt: None,
                    agent_id: None,
                    context_used: None,
                    model: None,
                    background: true,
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
    (agent, child)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_background_result_that_could_not_be_delivered_is_delivered_after_recovery() {
    let release = Arc::new(Notify::new());
    let fixture = fixture(Arc::new({
        let release = Arc::clone(&release);
        move |turn, io| {
            let release = Arc::clone(&release);
            Box::pin(async move {
                if turn.input.text == "review it" {
                    release.notified().await;
                    io.emit(reply("verdict", "looks fine")).await;
                }
                Outcome::done()
            })
        }
    }))
    .await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let (agent, child) = background_agent(&fixture, &parent).await;
    fixture.hub.resume_pending();
    test_support::wait::eventually(
        "the agent to start",
        test_support::wait::LIVENESS,
        || async { fixture.delivered(&child).await },
    )
    .await;
    let disk =
        rusqlite::Connection::open(fixture.dir.path().join("forge").join("forge.sqlite3")).unwrap();
    disk.busy_timeout(test_support::wait::LIVENESS).unwrap();
    disk.execute(
        &include_str!("fill_disk_for_thread.sql").replace("__THREAD__", &parent.id.to_string()),
        [],
    )
    .unwrap();

    release.notify_one();
    test_support::wait::eventually(
        "the agent's run to end",
        test_support::wait::LIVENESS,
        || async {
            !fixture.hub.is_live(&child)
                && store
                    .latest_run(&child)
                    .await
                    .unwrap()
                    .is_some_and(|run| run.status() == RunStatus::Done)
        },
    )
    .await;
    fixture.quiescent().await;
    disk.execute_batch(include_str!("drop_disk_full.sql"))
        .unwrap();
    fixture.hub.reconcile_agents().await;

    let reports: Vec<Item> = fixture
        .items()
        .await
        .into_iter()
        .filter(|item| {
            matches!(&item.kind, ItemKind::UserMessage { from_agent: Some(from), .. } if *from == agent)
        })
        .collect();
    assert_eq!(
        reports.len(),
        1,
        "the parent hears of its agent exactly once"
    );
    assert!(
        reports[0]
            .preview()
            .is_some_and(|text| text.contains("looks fine"))
    );
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_background_agent_reports_to_its_parent_in_a_managed_generation() {
    let fixture = fixture_in_generation(Arc::new(|turn, io| {
        Box::pin(async move {
            if turn.input.text == "review it" {
                io.emit(reply("verdict", "looks fine")).await;
            }
            Outcome::done()
        })
    }))
    .await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let (agent, child) = background_agent(&fixture, &parent).await;
    fixture.hub.resume_pending();
    test_support::wait::eventually(
        "the parent to hear its agent finished",
        test_support::wait::LIVENESS,
        || async {
            fixture
                .items()
                .await
                .iter()
                .any(|item| {
                    matches!(&item.kind, ItemKind::UserMessage { from_agent: Some(from), .. } if *from == agent)
                })
        },
    )
    .await;
    assert_eq!(
        store.item(&agent).await.unwrap().unwrap().status,
        Status::Done,
        "the agent row of {child} stops running"
    );
    fixture.hub.shutdown();
}

async fn reports_from(fixture: &Fixture, agent: &ItemId) -> usize {
    fixture
        .items()
        .await
        .iter()
        .filter(|item| {
            matches!(&item.kind, ItemKind::UserMessage { from_agent: Some(from), .. } if from == agent)
        })
        .count()
}

async fn reported(fixture: &Fixture, agent: &ItemId, count: usize) {
    test_support::wait::eventually(
        "the parent to hear of its agent",
        test_support::wait::LIVENESS,
        || async { reports_from(fixture, agent).await == count },
    )
    .await;
}

async fn agent_reaches(fixture: &Fixture, agent: &ItemId, status: Status) {
    test_support::wait::eventually(
        "the agent row to reach its status",
        test_support::wait::LIVENESS,
        || async {
            fixture
                .hub
                .store()
                .item(agent)
                .await
                .unwrap()
                .unwrap()
                .status
                == status
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settled_agent_that_is_woken_works_again_and_reports_again() {
    let release = Arc::new(Notify::new());
    let fixture = fixture_in_generation(Arc::new({
        let release = Arc::clone(&release);
        move |turn, io| {
            let release = Arc::clone(&release);
            Box::pin(async move {
                match turn.input.text.as_str() {
                    "review it" => io.emit(reply("verdict", "looks fine")).await,
                    "Your reviewers finished." => {
                        release.notified().await;
                        io.emit(reply("final", "all reviewed")).await;
                    }
                    _ => {}
                }
                Outcome::done()
            })
        }
    }))
    .await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let (agent, child) = background_agent(&fixture, &parent).await;
    fixture.hub.resume_pending();
    reported(&fixture, &agent, 1).await;
    agent_reaches(&fixture, &agent, Status::Done).await;
    fixture
        .hub
        .send_message(&child, message("Your reviewers finished."))
        .await
        .unwrap();
    agent_reaches(&fixture, &agent, Status::Running).await;
    release.notify_one();
    reported(&fixture, &agent, 2).await;
    agent_reaches(&fixture, &agent, Status::Done).await;
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_follow_up_cancelled_before_it_runs_settles_without_reporting_again() {
    let fixture = fixture_in_generation(Arc::new(|turn, io| {
        Box::pin(async move {
            if turn.input.text == "review it" {
                io.emit(reply("verdict", "looks fine")).await;
            }
            Outcome::done()
        })
    }))
    .await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let (agent, child) = background_agent(&fixture, &parent).await;
    fixture.hub.resume_pending();
    reported(&fixture, &agent, 1).await;
    agent_reaches(&fixture, &agent, Status::Done).await;
    fixture.quiescent().await;
    fixture
        .hub
        .generation()
        .unwrap()
        .set_phase(runtime::Phase::Standby);
    let info = fixture
        .hub
        .message_agent(
            &fixture.thread_id,
            agent.as_str(),
            ThreadMessage::text("One more thing."),
        )
        .await
        .unwrap();
    assert_eq!(info.state, AgentState::Working);
    fixture.hub.cancel(&child).await.unwrap();
    agent_reaches(&fixture, &agent, Status::Done).await;
    assert_eq!(
        reports_from(&fixture, &agent).await,
        1,
        "the parent hears the agent's old result only once"
    );
    fixture.hub.shutdown();
}

async fn overview_agents(fixture: &Fixture) -> Vec<ItemId> {
    fixture
        .hub
        .store()
        .inspector(&fixture.thread_id)
        .await
        .unwrap()
        .agents
        .into_iter()
        .map(|agent| agent.id)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_agent_leaves_the_thread_overview_without_its_parent_asking() {
    let release = Arc::new(Notify::new());
    let fixture = fixture_in_generation(Arc::new({
        let release = Arc::clone(&release);
        move |turn, io| {
            let release = Arc::clone(&release);
            Box::pin(async move {
                if turn.input.text == "review it" {
                    release.notified().await;
                    io.emit(reply("verdict", "looks fine")).await;
                }
                Outcome::done()
            })
        }
    }))
    .await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let (agent, child) = background_agent(&fixture, &parent).await;
    fixture.hub.resume_pending();
    test_support::wait::eventually(
        "the agent to start",
        test_support::wait::LIVENESS,
        || async { fixture.delivered(&child).await },
    )
    .await;
    assert_eq!(overview_agents(&fixture).await, vec![agent.clone()]);
    release.notify_one();
    test_support::wait::eventually(
        "the finished agent to leave the overview",
        test_support::wait::LIVENESS,
        || async { overview_agents(&fixture).await.is_empty() },
    )
    .await;
    assert_eq!(
        store.item(&agent).await.unwrap().unwrap().status,
        Status::Done
    );
    fixture.hub.shutdown();
}

fn asks(blocking: bool) -> EngineEvent {
    EngineEvent::Item {
        key: "scope".into(),
        parent: None,
        status: Status::AwaitingUser,
        kind: ItemKind::Question {
            blocking,
            questions: vec![artisan_api::Question {
                id: "scope".into(),
                header: None,
                text: "Which part should I review?".into(),
                multi_select: false,
                options: vec![artisan_api::QuestionOption {
                    id: "option-0".into(),
                    label: "The store".into(),
                    description: None,
                }]
                .into(),
            }]
            .into(),
            answers: None,
            answer_text: None,
        },
    }
}

async fn heard(fixture: &Fixture, agent: &ItemId) -> Vec<String> {
    fixture
        .items()
        .await
        .iter()
        .filter(|item| {
            matches!(&item.kind, ItemKind::UserMessage { from_agent: Some(from), .. } if from == agent)
        })
        .filter_map(|item| item.preview().map(|text| text.to_string()))
        .collect()
}

async fn open_question(fixture: &Fixture, child: &ThreadId) -> ItemId {
    let found = Mutex::new(None);
    test_support::wait::eventually(
        "the agent to ask its question",
        test_support::wait::LIVENESS,
        || async {
            let open = fixture.hub.store().open_questions(child).await.unwrap();
            let asked = open.first().map(|asked| asked.id.clone());
            let any = asked.is_some();
            *found.lock().unwrap() = asked;
            any
        },
    )
    .await;
    found.into_inner().unwrap().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_finishes_with_an_optional_question_open_settles_and_reports_it() {
    let fixture = fixture_in_generation(Arc::new(|turn, io| {
        Box::pin(async move {
            if turn.input.text == "review it" {
                io.emit(asks(false)).await;
                io.emit(reply("verdict", "looks fine")).await;
            }
            Outcome::done()
        })
    }))
    .await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let (agent, child) = background_agent(&fixture, &parent).await;
    fixture.hub.resume_pending();
    agent_reaches(&fixture, &agent, Status::Done).await;
    test_support::wait::eventually(
        "the parent to hear the result",
        test_support::wait::LIVENESS,
        || async {
            heard(&fixture, &agent)
                .await
                .iter()
                .any(|text| text.contains("looks fine") && text.contains("without an answer to"))
        },
    )
    .await;
    assert!(store.open_questions(&child).await.unwrap().is_empty());
    assert!(!store.awaits_user(&fixture.thread_id).await.unwrap());
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blocking_question_goes_to_the_parent_whose_answer_reaches_the_agent() {
    let fixture = fixture_in_generation(Arc::new(|turn, mut io| {
        Box::pin(async move {
            if turn.input.text == "review it" {
                io.emit(asks(true)).await;
                let Some(Input::Answer { answer, .. }) = io.inbox.recv().await else {
                    return Outcome::failed("no answer came");
                };
                assert_eq!(
                    answer,
                    Answer::Question {
                        answers: vec![Some(artisan_api::QuestionAnswer::Choices {
                            ids: vec!["option-0".to_owned()].into()
                        })]
                    }
                );
                io.emit(reply("verdict", "the store looks fine")).await;
            }
            Outcome::done()
        })
    }))
    .await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let (agent, child) = background_agent(&fixture, &parent).await;
    fixture.hub.resume_pending();
    let question = open_question(&fixture, &child).await;
    reported(&fixture, &agent, 1).await;
    let asked = heard(&fixture, &agent).await.remove(0);
    assert!(
        asked.contains("Which part should I review?") && asked.contains(question.as_str()),
        "{asked}"
    );
    assert_eq!(
        store.item(&agent).await.unwrap().unwrap().status,
        Status::Running,
        "the parent thread does not wait on the user"
    );
    assert!(store.pending_requests().await.unwrap().is_empty());
    fixture
        .hub
        .answer_agent(
            &fixture.thread_id,
            agent.as_str(),
            &question,
            vec![Some(GivenAnswer::One("the store".into()))],
        )
        .await
        .unwrap();
    reported(&fixture, &agent, 2).await;
    agent_reaches(&fixture, &agent, Status::Done).await;
    fixture.hub.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_waiting_for_its_agent_gets_the_question_once_from_the_wait() {
    let release = Arc::new(Notify::new());
    let fixture = fixture_in_generation(Arc::new({
        let release = Arc::clone(&release);
        move |turn, io| {
            let release = Arc::clone(&release);
            Box::pin(async move {
                if turn.input.text == "review it" {
                    io.emit(asks(false)).await;
                    release.notified().await;
                    io.emit(reply("verdict", "looks fine")).await;
                }
                Outcome::done()
            })
        }
    }))
    .await;
    let store = fixture.hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let (agent, _) = background_agent(&fixture, &parent).await;
    let ids = [agent.to_string()];
    let wait = fixture
        .hub
        .wait_agents(&fixture.thread_id, &ids, false, Duration::from_secs(60));
    let (first, ()) = tokio::join!(wait, async {
        test_support::wait::eventually(
            "the parent to wait",
            test_support::wait::LIVENESS,
            || async { fixture.hub.inner.agents.awaited(&agent) },
        )
        .await;
        fixture.hub.resume_pending();
    });
    let first = first.unwrap();
    assert_eq!(first[0].state, AgentState::Working);
    assert_eq!(first[0].questions.len(), 1);
    release.notify_one();
    let second = fixture
        .hub
        .wait_agents(&fixture.thread_id, &ids, false, Duration::from_secs(60))
        .await
        .unwrap();
    assert_eq!(second[0].state, AgentState::Done);
    assert!(
        !heard(&fixture, &agent)
            .await
            .iter()
            .any(|text| text.contains("Which part should I review?")
                && text.contains("answer_agent")),
        "the wait already told the parent"
    );
    fixture.hub.shutdown();
}
