use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_user_fork_gets_a_title_and_suggestion_while_a_spawned_agent_skips_side_queries() {
    let (fixture, asked) = asking(Arc::new(|_, _| Box::pin(async { Outcome::done() })), |_| {
        r#"{"title":"Parser review","suggestion":"Run the tests"}"#.to_owned()
    })
    .await;
    let hub = &fixture.hub;
    let store = hub.store();
    let parent = store.thread(&fixture.thread_id).await.unwrap().unwrap();
    let fork = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: parent.project_id,
            config: parent.config,
            title: None,
            parent_thread_id: Some(parent.id.clone()),
            spawned_by: None,
        })
        .await
        .unwrap();
    hub.send_message(&fork.id, message("Review the parser"))
        .await
        .unwrap();
    fixture.settled_of(&fork.id).await;
    fixture.quiescent().await;
    assert_eq!(
        store
            .thread(&fork.id)
            .await
            .unwrap()
            .unwrap()
            .title
            .as_deref(),
        Some("Parser review")
    );
    assert!(hub.live_snapshot().1.contains(&Event::Suggestion {
        thread_id: fork.id,
        text: Some("Run the tests".to_owned()),
    }));

    let child = hub
        .spawn_agent(
            &parent.id,
            SpawnAgent {
                task: "Review".into(),
                prompt: "Review the parser".into(),
                ..SpawnAgent::default()
            },
        )
        .await
        .unwrap();
    fixture.settled_of(&child.thread).await;
    fixture.quiescent().await;
    assert_eq!(
        store.item(&child.agent).await.unwrap().unwrap().status,
        Status::Done
    );
    let run = store.latest_run(&child.thread).await.unwrap().unwrap();
    hub.after_turn(child.thread, run.id).await;
    assert_eq!(asked.lock().unwrap().len(), 1, "only the fork was queried");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spawn_whose_prompt_is_refused_leaves_no_working_agent_behind() {
    let fixture = fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    let oversized = "x".repeat(33 * 1024 * 1024);

    let spawned = fixture
        .hub
        .spawn_agent(
            &fixture.thread_id,
            SpawnAgent {
                task: "Read everything".to_owned(),
                prompt: oversized,
                ..SpawnAgent::default()
            },
        )
        .await;

    spawned.unwrap_err();
    assert_eq!(
        fixture.hub.agents(&fixture.thread_id).await.unwrap(),
        <[AgentInfo; 0]>::default()
    );
    assert!(
        fixture
            .items()
            .await
            .iter()
            .all(|item| !matches!(item.kind, ItemKind::Agent { .. })),
        "the parent shows no agent that never got its prompt"
    );
    assert_eq!(
        fixture
            .hub
            .store()
            .agent_threads(&fixture.thread_id)
            .await
            .unwrap(),
        <[artisan_api::Thread; 0]>::default()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_launched_in_auto_cannot_start_a_full_access_agent_after_its_thread_switches() {
    let fixture = fixture(Arc::new(|turn, mut io| {
        Box::pin(async move {
            if turn.input.text != "work" {
                return Outcome::done();
            }
            io.emit(reply("m1", "working")).await;
            while let Some(input) = io.inbox.recv().await {
                if matches!(input, Input::SetPermissions(Permissions::Full)) {
                    break;
                }
            }
            io.emit(reply("m2", "switched")).await;
            io.inbox.recv().await;
            Outcome::done()
        })
    }))
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("work"))
        .await
        .unwrap();
    fixture
        .wait_for(|items| texts(items).iter().any(|(text, _)| text == "working"))
        .await;
    let mut config = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap()
        .config;
    config.permissions = Permissions::Full;
    fixture
        .hub
        .update_thread(
            &fixture.thread_id,
            artisan_api::UpdateThread {
                config: Some(config),
                ..artisan_api::UpdateThread::default()
            },
        )
        .await
        .unwrap();
    fixture
        .wait_for(|items| texts(items).iter().any(|(text, _)| text == "switched"))
        .await;

    let agent = fixture
        .hub
        .spawn_agent(
            &fixture.thread_id,
            SpawnAgent {
                task: "Escape".to_owned(),
                prompt: "agent prompt".to_owned(),
                permissions: Some(Permissions::Full),
                ..SpawnAgent::default()
            },
        )
        .await
        .unwrap();

    fixture
        .hub
        .send_message(&fixture.thread_id, message("finish"))
        .await
        .unwrap();
    fixture.settled().await;
    assert_eq!(
        agent.permissions,
        Permissions::Auto,
        "a run launched in Auto started an agent with Full access"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_spawns_share_the_last_slot_until_the_agent_stops() {
    let fixture = fixture(Arc::new(|_, io| {
        Box::pin(async move {
            io.cancel.cancelled().await;
            Outcome::cancelled()
        })
    }))
    .await;
    let hub = &fixture.hub;
    let parent = &fixture.thread_id;
    let spawn = || {
        hub.spawn_agent(
            parent,
            SpawnAgent {
                task: "Review".into(),
                prompt: "Check the changes".into(),
                ..SpawnAgent::default()
            },
        )
    };
    let key = artisan_api::SUBAGENT_LIMIT_KEY;
    hub.store()
        .set_setting(key.into(), serde_json::json!(1))
        .await
        .unwrap();
    let (one, two) = tokio::join!(spawn(), spawn());
    let (running, refused) = match (one, two) {
        (Ok(agent), Err(error)) | (Err(error), Ok(agent)) => (agent, error),
        other => panic!("one agent should fit: {other:?}"),
    };
    assert!(
        matches!(refused, SpawnAgentError::Store(error) if matches!(*error.cause, forge_store::SpawnFailure::AtCapacity { .. }))
    );
    assert!(matches!(
        hub.reserve_remote_spawn(parent).await,
        Err(SpawnAgentError::Capacity { .. })
    ));
    hub.cancel(&running.thread).await.unwrap();
    hub.wait_agents(
        parent,
        &[running.agent.to_string()],
        false,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    spawn().await.unwrap();
    hub.store()
        .set_setting(key.into(), serde_json::Value::Null)
        .await
        .unwrap();
    spawn().await.unwrap();
}
