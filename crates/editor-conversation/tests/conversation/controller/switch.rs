use super::*;
use artisan_api::Status;
use editor_core::{ForgeClient, HostConfig, HostKind};

const HOST: &str = "switch-host";

fn fixture() -> (tempfile::TempDir, std::net::TcpListener, Core, Conversation) {
    let directory = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let config = HostConfig {
        id: HostId(HOST.into()),
        name: "Switch Forge".into(),
        address: listener.local_addr().unwrap().to_string(),
        fingerprint: "0".repeat(64).into(),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(
        &config.address,
        &config.fingerprint,
        &core.identities().unwrap().classical,
    )
    .unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    let mut conversation = Conversation::new(&core);
    conversation.open_thread(&mut core, config.id, ThreadId("first".into()));
    (directory, listener, core, conversation)
}

fn page(thread: &str) -> ItemsPage {
    ItemsPage {
        items: vec![Item {
            id: ItemId(format!("{thread}-item")),
            thread_id: ThreadId(thread.into()),
            position: 1,
            seq: 1,
            run_id: None,
            parent_id: None,
            status: Status::Done,
            created_at: 0,
            updated_at: 0,
            kind: ItemKind::UserMessage {
                text: thread.into(),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: None,
            },
        }],
        runs: Vec::new(),
        more: false,
        work: Vec::new(),
    }
}

fn deliver(conversation: &mut Conversation, core: &mut Core, completion: Completion) {
    runtime()
        .block_on(conversation.delivery.sender().send(completion))
        .unwrap();
    assert!(conversation.drain(core));
}

fn page_for(origin: Origin, fetch: Fetch, thread: &str) -> Completion {
    Completion::Page {
        validated: None,
        origin,
        fetch,
        asked: Instant::now(),
        result: Ok(page(thread)),
    }
}

fn current(conversation: &Conversation) -> Origin {
    Origin {
        host: conversation.open.as_ref().unwrap().0.clone(),
        instance: conversation.host_instance.unwrap(),
        generation: conversation.generation,
    }
}

fn held(conversation: &Conversation) -> Origin {
    conversation.pending.as_ref().unwrap().origin.clone()
}

fn land(conversation: &mut Conversation, core: &mut Core, thread: &str) {
    let origin = current(conversation);
    deliver(conversation, core, page_for(origin, Fetch::Tail, thread));
    conversation.landed();
}

fn shown(conversation: &Conversation) -> &str {
    conversation.open.as_ref().unwrap().1.as_str()
}

fn holds(conversation: &Conversation, thread: &str) -> bool {
    conversation
        .view
        .as_ref()
        .is_some_and(|view| view.item(&ItemId(format!("{thread}-item"))).is_some())
}

#[test]
fn a_switch_keeps_the_settled_thread_on_screen_until_the_next_page_arrives() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");

    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));

    assert_eq!(shown(&conversation), "first");
    assert!(holds(&conversation, "first"));
    assert!(!conversation.is_landing());

    let origin = held(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "second"),
    );

    assert_eq!(shown(&conversation), "second");
    assert!(holds(&conversation, "second"));
    assert!(conversation.pending.is_none());
    assert!(matches!(
        conversation.landing,
        Some(Landing::Settling { .. })
    ));
}

#[test]
fn a_slow_switch_falls_back_to_loading_and_keeps_the_request_in_flight() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));

    let origin = held(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        Completion::Held {
            origin: origin.clone(),
        },
    );

    assert_eq!(shown(&conversation), "second");
    assert_eq!(conversation.landing, Some(Landing::Loading));
    assert!(conversation.page_task.is_some());

    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "second"),
    );
    assert!(holds(&conversation, "second"));
}

#[test]
fn going_back_before_the_page_arrives_cancels_the_switch_and_lands_at_the_latest_message() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));
    let origin = held(&conversation);
    conversation.scroll_actions();

    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("first".into()));

    assert!(conversation.pending.is_none());
    assert_eq!(conversation.scroll_actions(), [ScrollAction::Tail]);
    assert!(conversation.is_landing());
    assert!(conversation.reveal_started.is_none());
    runtime()
        .block_on(
            conversation
                .delivery
                .sender()
                .send(page_for(origin, Fetch::Tail, "second")),
        )
        .unwrap();
    assert!(!conversation.drain(&mut core));
    assert_eq!(shown(&conversation), "first");
    assert!(holds(&conversation, "first"));
}

#[test]
fn returning_to_a_parked_thread_measures_its_cached_rows_while_refreshing() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));
    let origin = held(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "second"),
    );
    conversation.landed();
    conversation.scroll_actions();

    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("first".into()));

    assert_eq!(shown(&conversation), "first");
    assert!(holds(&conversation, "first"));
    assert!(!conversation.rows.is_empty());
    assert_eq!(
        conversation.view.as_ref().unwrap().viewport.requested,
        Some(Fetch::Refresh)
    );
    assert_eq!(conversation.scroll_actions(), [ScrollAction::Tail]);
    assert!(conversation.is_landing());
    assert!(conversation.reveal_started.is_none());
}

#[test]
fn a_reset_forgets_the_parked_threads_of_its_host() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));
    let origin = held(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "second"),
    );
    assert_eq!(conversation.parked.len(), 1);

    conversation.host_event(&core, &HostEvent::Reset, false);
    conversation.finish_events(&core);

    assert!(conversation.parked.is_empty());
}

#[test]
fn returning_to_a_parked_thread_whose_latest_rows_were_evicted_waits_for_them() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    conversation.view.as_mut().unwrap().viewport.gap = Some(1);
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));
    let origin = held(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "second"),
    );
    conversation.landed();
    conversation.scroll_actions();

    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("first".into()));

    assert!(conversation.is_landing());
    assert!(conversation.reveal(Instant::now()) <= 0.0);
    assert_eq!(
        conversation.scroll_actions(),
        <[ScrollAction; 0]>::default()
    );
    let origin = current(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "first"),
    );
    assert_eq!(conversation.scroll_actions(), [ScrollAction::End]);
    assert!(matches!(
        super::super::adapter::resolve_scroll(&conversation, &ScrollAction::End, false),
        super::super::adapter::ScrollResolution::Ready(
            super::super::adapter::ScrollDirective::FollowEnd
        )
    ));
}

#[test]
fn coming_back_while_evicted_rows_load_keeps_the_request_in_flight() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    conversation.view.as_mut().unwrap().viewport.gap = Some(1);
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));
    let origin = held(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "second"),
    );
    let thread = Screen::Thread {
        host: HostId(HOST.into()),
        thread: ThreadId("first".into()),
    };
    core.navigate(thread.clone());
    conversation.sync_screen(&mut core);
    let asked = conversation
        .page_task
        .as_ref()
        .map(|task| task.abort_handle().id());
    assert!(asked.is_some());

    core.navigate(Screen::Usage);
    conversation.sync_screen(&mut core);
    core.navigate(thread);
    conversation.sync_screen(&mut core);

    assert_eq!(
        conversation
            .page_task
            .as_ref()
            .map(|task| task.abort_handle().id()),
        asked
    );
    assert_eq!(conversation.landing, Some(Landing::Loading));
}

#[test]
fn coming_back_from_another_screen_lands_the_open_thread_at_the_latest_message() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    conversation.viewport(
        &core,
        Input::ScrolledAway {
            anchor: 1,
            through: 1,
        },
    );
    conversation.scroll_actions();
    let thread = Screen::Thread {
        host: HostId(HOST.into()),
        thread: ThreadId("first".into()),
    };
    core.navigate(thread.clone());
    conversation.sync_screen(&mut core);
    assert_eq!(
        conversation.scroll_actions(),
        <[ScrollAction; 0]>::default()
    );

    core.navigate(Screen::Usage);
    conversation.sync_screen(&mut core);
    core.navigate(thread);
    conversation.sync_screen(&mut core);

    assert_eq!(conversation.scroll_actions(), [ScrollAction::Tail]);
    assert!(
        conversation
            .view
            .as_ref()
            .unwrap()
            .viewport
            .state()
            .is_following()
    );
    assert!(conversation.is_landing());
    assert!(conversation.reveal_started.is_none());
}

#[test]
fn a_thread_too_short_to_scroll_follows_new_messages() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");

    assert!(matches!(
        super::super::scroll::scrolled(&conversation, 0..1, true),
        Some(Input::BottomReached)
    ));
}

#[test]
fn coming_back_while_the_first_page_loads_keeps_waiting_for_it() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    let thread = Screen::Thread {
        host: HostId(HOST.into()),
        thread: ThreadId("first".into()),
    };
    core.navigate(thread.clone());
    conversation.sync_screen(&mut core);

    core.navigate(Screen::Usage);
    conversation.sync_screen(&mut core);
    core.navigate(thread);
    conversation.sync_screen(&mut core);

    assert_eq!(conversation.landing, Some(Landing::Loading));
    assert!(conversation.reveal_started.is_none());
    let origin = current(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "first"),
    );
    assert!(conversation.is_landing());
    let actions = conversation.scroll_actions();
    assert!(!actions.is_empty());
    assert!(actions.iter().all(|action| matches!(
        super::super::adapter::resolve_scroll(&conversation, action, false),
        super::super::adapter::ScrollResolution::Ready(
            super::super::adapter::ScrollDirective::FollowEnd
        )
    )));
}

fn answering(conversation: &Conversation, id: &ItemId) -> Option<u64> {
    match conversation.view.as_ref()?.answers.get(id)? {
        ItemAnswer::Sending { request, .. } => Some(request.0),
        ItemAnswer::Answered { .. } | ItemAnswer::Failed(_) => None,
    }
}

#[test]
fn an_answer_abandoned_by_leaving_the_thread_can_be_given_again_on_return() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    let asked = ItemId("first-item".into());
    let approve = Answer::Approval {
        decision: artisan_api::Decision::AllowOnce,
    };
    conversation.answer(&core, asked.clone(), approve.clone());
    let abandoned = answering(&conversation, &asked).expect("the answer is being sent");

    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));
    let origin = held(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "second"),
    );
    conversation.landed();
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("first".into()));

    assert_eq!(shown(&conversation), "first");
    assert!(
        conversation
            .view
            .as_ref()
            .unwrap()
            .answers
            .get(&asked)
            .is_none(),
        "the cancelled send leaves the card's controls enabled"
    );
    conversation.answer(&core, asked.clone(), approve);
    let again = answering(&conversation, &asked).expect("the answer is sent again");
    assert_ne!(again, abandoned, "answering again starts a new send");
}

fn awaiting(thread: &str) -> ItemsPage {
    let mut page = page(thread);
    for item in &mut page.items {
        item.status = Status::AwaitingUser;
    }
    page
}

#[test]
fn an_accepted_answer_stays_answered_after_leaving_and_returning_to_the_thread() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    let origin = current(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        Completion::Page {
            validated: None,
            origin,
            fetch: Fetch::Tail,
            asked: Instant::now(),
            result: Ok(awaiting("first")),
        },
    );
    conversation.landed();
    let asked = ItemId("first-item".into());
    conversation.answer(
        &core,
        asked.clone(),
        Answer::Approval {
            decision: artisan_api::Decision::AllowOnce,
        },
    );
    let request = answering(&conversation, &asked).expect("the answer is being sent");
    let origin = current(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        Completion::Answer {
            origin,
            item: asked.clone(),
            request: AnswerRequest(request),
            result: Ok(()),
        },
    );

    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));
    let origin = held(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        page_for(origin, Fetch::Tail, "second"),
    );
    conversation.landed();
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("first".into()));

    assert_eq!(shown(&conversation), "first");
    assert!(
        conversation.view.as_ref().unwrap().answer_blocks(&asked),
        "Forge accepted the answer, so the returned card still holds its controls"
    );
    conversation.answer(
        &core,
        asked.clone(),
        Answer::Approval {
            decision: artisan_api::Decision::AllowOnce,
        },
    );
    assert_eq!(
        answering(&conversation, &asked),
        None,
        "an accepted answer is not sent twice after returning"
    );
}

#[test]
fn opening_a_thread_adopts_its_done_run_into_the_host_and_tracks_skill_mention_need() {
    use artisan_api::{EngineId, Run, RunId, RunOutcome, RunState, Usage};

    let (_dir, _listener, mut core, mut conversation) = fixture();
    let host_id = HostId(HOST.into());
    let thread_id = ThreadId("first".into());
    assert!(!core.host(&host_id).unwrap().runs.contains_key(&thread_id));

    let mut plain = page("first");
    plain.runs.push(Run {
        id: RunId::from("done-run"),
        thread_id: thread_id.clone(),
        engine: EngineId::Claude,
        model: Some("claude-opus".into()),
        config: None,
        input_cutoff: 0,
        state: RunState::Finished {
            outcome: RunOutcome::Done,
            error: None,
            ended_at: 200,
        },
        usage: Usage {
            context_used: Some(42_000),
            context_window: Some(200_000),
            ..Usage::default()
        },
        session_id: None,
        seq: 10,
        started_at: 100,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    });
    let origin = current(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        Completion::Page {
            validated: None,
            origin,
            fetch: Fetch::Tail,
            asked: Instant::now(),
            result: Ok(plain),
        },
    );

    let adopted = core
        .host(&host_id)
        .unwrap()
        .runs
        .get(&thread_id)
        .expect("opening a thread populates host.runs from the transcript page");
    assert_eq!(adopted.id, RunId::from("done-run"));
    assert_eq!(adopted.usage.context_used, Some(42_000));
    assert!(
        conversation.wants_skill_catalog().is_none(),
        "a thread without $ mentions does not require the skill catalog"
    );

    conversation.open_thread(&mut core, host_id, ThreadId("second".into()));
    let mut with_skill = page("second");
    with_skill.items[0].kind = ItemKind::UserMessage {
        text: "run $review on this".into(),
        images: Vec::new(),
        steer: false,
        from_agent: None,
        sender: None,
    };
    let origin = current(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        Completion::Page {
            validated: None,
            origin,
            fetch: Fetch::Tail,
            asked: Instant::now(),
            result: Ok(with_skill),
        },
    );
    assert!(
        conversation.wants_skill_catalog().is_some(),
        "a thread with a $ mention requests the skill catalog"
    );
}

#[test]
fn a_restart_shows_the_previous_conversation_before_its_conditional_refresh_returns() {
    use test_support::editor::core::{StubbedHost, reopen_core};
    use test_support::editor::forge::empty_state;
    use test_support::wait::{LIVENESS, wait_until};

    let thread: artisan_api::Thread = serde_json::from_value(serde_json::json!({
        "id": "first", "project_id": "project", "title": "Offline startup",
        "config": {"engine": "claude"}, "activity_seq": 1, "read_seq": 1, "seq": 1,
        "created_at": 0, "updated_at": 0, "archived": false
    }))
    .unwrap();
    let state = artisan_api::State {
        head: 41,
        threads: vec![thread.clone()],
        ..empty_state()
    };
    let StubbedHost {
        mut core,
        forge,
        directory,
        host,
    } = StubbedHost::start(state, axum::Router::new());
    let screen = Screen::Thread {
        host: host.clone(),
        thread: thread.id,
    };
    core.navigate(screen.clone());
    let mut conversation = Conversation::new(&core);
    conversation.sync_screen(&mut core);
    forge
        .take("GET", "/threads/first/transcript")
        .respond(page("first"));
    let saved = directory.path().join("last-conversation.json");
    let sidebar = directory.path().join("snapshots/stub-forge.json");
    wait_until(
        "the initial conversation is available on disk",
        LIVENESS,
        || {
            conversation.drain(&mut core);
            holds(&conversation, "first") && sidebar.exists() && saved.exists()
        },
    );
    assert!(
        !std::fs::read_to_string(&saved)
            .unwrap()
            .contains("first-item")
    );
    drop(conversation);
    drop(core);

    let mut core = reopen_core(directory.path());
    wait_until("the saved computer is paired", LIVENESS, || {
        core.drain_with(|_, _| {});
        core.host(&host).is_some()
    });
    assert_eq!(core.screen(), &screen);
    let mut conversation = Conversation::new(&core);
    conversation.sync_screen(&mut core);
    assert!(holds(&conversation, "first"));
    assert!(!conversation.rows.is_empty());
    assert!(conversation.view.as_ref().unwrap().viewport.can_present());
    let refresh = forge.take("GET", "/threads/first/transcript");
    assert!(refresh.query().unwrap().contains("resume=41"));
    refresh.respond(serde_json::Value::Null);
    wait_until("the unchanged transcript was confirmed", LIVENESS, || {
        conversation.drain(&mut core);
        conversation.page_task.is_none()
    });
    assert!(holds(&conversation, "first"));
    core.account_mut().sign_out();
    wait_until("sign-out clears the last conversation", LIVENESS, || {
        core.drain_with(|_, _| {});
        core.host(&host).is_none()
            && std::fs::read_to_string(&saved).is_ok_and(|text| text == "null")
    });
}

#[test]
fn a_queued_page_cannot_consume_the_next_switch_on_the_same_host() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    land(&mut conversation, &mut core, "first");
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("second".into()));
    let stale = held(&conversation);
    let sender = conversation.delivery.sender();
    runtime()
        .block_on(sender.send(page_for(stale.clone(), Fetch::Tail, "second")))
        .unwrap();
    runtime()
        .block_on(sender.send(Completion::Held { origin: stale }))
        .unwrap();
    conversation.open_thread(&mut core, HostId(HOST.into()), ThreadId("third".into()));
    let current = held(&conversation);
    conversation.drain(&mut core);
    assert_eq!(shown(&conversation), "first");
    assert_eq!(held(&conversation), current);
    deliver(
        &mut conversation,
        &mut core,
        page_for(current, Fetch::Tail, "third"),
    );
    assert_eq!(shown(&conversation), "third");
    assert!(holds(&conversation, "third"));
    assert!(!holds(&conversation, "second"));
}
