use super::*;
use artisan_api::Status;
use editor_core::{Clock, ForgeClient, HostConfig, HostKind};
use test_support::clock::ManualClock;

fn fixture() -> (tempfile::TempDir, std::net::TcpListener, Core, Conversation) {
    fixture_at(Clock::system())
}

pub(super) fn fixture_at(
    clock: Clock,
) -> (tempfile::TempDir, std::net::TcpListener, Core, Conversation) {
    let directory = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut core = test_support::editor::core::test_core_with_clock(directory.path(), clock);
    let config = HostConfig {
        id: HostId("reset-host".into()),
        name: "Reset Forge".into(),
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
    conversation.open_thread(&mut core, config.id, ThreadId("thread".into()));
    (directory, listener, core, conversation)
}

pub(super) fn origin(conversation: &Conversation) -> Origin {
    Origin {
        host: conversation.open.as_ref().unwrap().0.clone(),
        instance: conversation.host_instance.unwrap(),
        generation: conversation.generation,
    }
}

fn page(id: &str) -> ItemsPage {
    ItemsPage {
        items: vec![Item {
            id: ItemId(id.into()),
            thread_id: ThreadId("thread".into()),
            position: 1,
            seq: 1,
            run_id: None,
            parent_id: None,
            status: Status::Done,
            created_at: 0,
            updated_at: 0,
            kind: ItemKind::UserMessage {
                text: id.into(),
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

pub(super) fn enqueue(conversation: &Conversation, completion: Completion) {
    runtime()
        .block_on(conversation.delivery.sender().send(completion))
        .unwrap();
}

pub(super) fn finish_tail(conversation: &mut Conversation, core: &mut Core) {
    enqueue(
        conversation,
        Completion::Page {
            validated: None,
            origin: origin(conversation),
            fetch: Fetch::Tail,
            asked: Instant::now(),
            result: Ok(page("current")),
        },
    );
    assert!(conversation.drain(core));
    assert!(conversation.page_task.is_none());
    let view = conversation.view.as_ref().unwrap();
    assert!(!view.viewport.in_flight);
    assert!(view.viewport.loaded());
    assert!(view.item(&ItemId("stale".into())).is_none());
    assert!(view.item(&ItemId("current".into())).is_some());
    assert!(
        conversation
            .rows
            .iter()
            .any(|(row, _)| row.anchor() == Some(&ItemId("current".into())))
    );
}

#[test]
fn reset_rejects_queued_pages_and_preserves_the_new_tail_until_it_loads() {
    for fetch in [Fetch::Tail, Fetch::Older { before: 10 }] {
        let (_directory, _listener, mut core, mut conversation) = fixture();
        let previous = origin(&conversation);
        enqueue(
            &conversation,
            Completion::Page {
                validated: None,
                origin: previous.clone(),
                fetch,
                asked: Instant::now(),
                result: Ok(page("stale")),
            },
        );

        conversation.host_event(&core, &HostEvent::Reset, false);
        conversation.finish_events(&core);

        assert_ne!(conversation.generation, previous.generation);
        assert!(!conversation.drain(&mut core));
        assert!(conversation.page_task.is_some());
        assert!(conversation.rows.is_empty());
        assert_eq!(
            conversation.view.as_ref().unwrap().viewport.requested,
            Some(Fetch::Tail)
        );
        assert!(conversation.view.as_ref().unwrap().viewport.in_flight);
        finish_tail(&mut conversation, &mut core);
    }
}

#[test]
fn mismatched_fetch_in_current_generation_does_not_cancel_the_active_tail() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    enqueue(
        &conversation,
        Completion::Page {
            validated: None,
            origin: origin(&conversation),
            fetch: Fetch::Older { before: 10 },
            asked: Instant::now(),
            result: Ok(page("stale")),
        },
    );

    assert!(!conversation.drain(&mut core));
    assert!(conversation.page_task.is_some());
    assert!(conversation.view.as_ref().unwrap().viewport.in_flight);
    finish_tail(&mut conversation, &mut core);
}

#[test]
fn reset_rejects_queued_work_even_when_the_new_span_reuses_its_position() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    let previous = origin(&conversation);
    enqueue(
        &conversation,
        Completion::Work {
            origin: previous,
            first: 10,
            result: Err(CallError {
                forge: editor_core::client::ForgeName::Unnamed,
                method: "GET".parse().expect("GET is an HTTP method"),
                path: "/threads/thread/work".into(),
                failure: Box::new(editor_core::client::CallFailure::Inconsistent {
                    check: "stale work failed",
                }),
            }),
        },
    );
    conversation.host_event(&core, &HostEvent::Reset, false);
    conversation.finish_events(&core);
    conversation.work_reading = Some(10);
    conversation.work_task = Some(AbortOnDropHandle::new(
        runtime().spawn(std::future::pending()),
    ));

    assert!(!conversation.drain(&mut core));
    assert_eq!(conversation.work_reading, Some(10));
    assert!(conversation.work_task.is_some());
    assert!(conversation.load_error.is_none());
    enqueue(
        &conversation,
        Completion::Work {
            origin: origin(&conversation),
            first: 10,
            result: Ok(ItemsPage {
                items: Vec::new(),
                runs: Vec::new(),
                more: false,
                work: Vec::new(),
            }),
        },
    );
    assert!(conversation.drain(&mut core));
    assert!(conversation.work_task.is_none());
    assert!(conversation.work_reading.is_none());
    finish_tail(&mut conversation, &mut core);
}

#[test]
fn reset_restarts_pending_agent_context_without_accepting_its_old_completion() {
    let (_directory, _listener, mut core, mut conversation) = fixture();
    conversation.agent = Some(ItemId("agent".into()));
    conversation.agent_task = Some(AbortOnDropHandle::new(
        runtime().spawn(std::future::pending()),
    ));
    let previous = origin(&conversation);
    enqueue(
        &conversation,
        Completion::Agent {
            origin: previous.clone(),
            context: BTreeMap::new(),
            error: Some(LoadFailure::Ancestry {
                problem: Problem::new("stale ancestry failure"),
            }),
            effects: Vec::new(),
        },
    );

    conversation.host_event(&core, &HostEvent::Reset, false);
    conversation.finish_events(&core);

    assert_ne!(conversation.generation, previous.generation);
    assert_eq!(conversation.agent, Some(ItemId("agent".into())));
    assert!(conversation.agent_task.is_some());
    assert!(!conversation.drain(&mut core));
    assert!(conversation.agent_task.is_some());
    assert!(conversation.load_error.is_none());
}

#[test]
fn the_landing_lock_holds_until_the_first_page_arrives() {
    let clock = ManualClock::starting_at(1_700_000_000_000);
    let (_directory, _listener, mut core, mut conversation) = fixture_at(clock.clock());
    let an_hour = std::time::Duration::from_secs(3600);

    assert_eq!(conversation.landing, Some(Landing::Loading));
    clock.advance(an_hour);
    assert!(!conversation.expire_landing());
    assert!(conversation.is_landing());

    finish_tail(&mut conversation, &mut core);

    assert!(matches!(
        conversation.landing,
        Some(Landing::Settling { .. })
    ));
    conversation.host_event(&core, &HostEvent::Reset, false);
    conversation.finish_events(&core);
    assert_eq!(conversation.landing, Some(Landing::Loading));
    clock.advance(an_hour);
    assert!(!conversation.expire_landing());

    finish_tail(&mut conversation, &mut core);
    assert!(conversation.is_landing());
    assert!(!conversation.expire_landing());
    clock.advance(LANDING_SETTLE);
    assert!(conversation.expire_landing());
    conversation.skip_reveal();
    assert!(conversation.is_landing());
    assert!(conversation.landing_wait().is_none());
    conversation.landed();
    assert!(!conversation.is_landing());
}
