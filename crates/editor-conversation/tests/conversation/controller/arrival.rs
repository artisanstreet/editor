use super::reset_tests::{finish_tail, fixture_at};
use super::*;
use artisan_api::{Phase, Status};
use std::time::Duration;
use test_support::clock::ManualClock;

fn reply(thread: &ThreadId) -> Arc<Item> {
    Arc::new(Item {
        id: ItemId("reply".into()),
        thread_id: thread.clone(),
        position: 2,
        seq: 2,
        run_id: None,
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind: ItemKind::AssistantMessage {
            text: "Done.".into(),
            phase: Phase::Final,
        },
    })
}

#[test]
fn a_watched_reply_stays_new_for_two_seconds_of_the_conversation_clock() {
    let clock = ManualClock::starting_at(1_700_000_000_000);
    let (_directory, _listener, mut core, mut conversation) = fixture_at(clock.clock());
    finish_tail(&mut conversation, &mut core);
    conversation.landed();
    let thread = conversation.open.as_ref().unwrap().1.clone();
    let reply = reply(&thread);

    conversation.host_event(&core, &HostEvent::Item(Arc::clone(&reply)), true);
    conversation.finish_events(&core);

    let fresh = |conversation: &Conversation| {
        conversation
            .view
            .as_ref()
            .unwrap()
            .ui
            .get(&reply.id)
            .is_some_and(|ui| ui.fresh(conversation.clock().now()))
    };
    assert!(
        fresh(&conversation),
        "a reply that just arrived animates in"
    );
    clock.advance(Duration::from_millis(1_999));
    assert!(fresh(&conversation));
    clock.advance(Duration::from_millis(1));
    assert!(
        !fresh(&conversation),
        "two seconds on the conversation clock later the reply is shown as settled"
    );
}

#[test]
fn a_sent_message_arrives_once_when_it_first_shows_and_not_again_when_forge_echoes_it() {
    let clock = ManualClock::starting_at(1_700_000_000_000);
    let (_directory, _listener, mut core, mut conversation) = fixture_at(clock.clock());
    finish_tail(&mut conversation, &mut core);
    conversation.landed();
    let (host, thread) = conversation.open.clone().unwrap();
    let sent = ItemId("sent".into());
    let forge = core.host_mut(&host).unwrap();
    let attempt = forge.send_receipt().attempt();
    forge.begin_send(editor_core::LocalSend {
        attempt,
        thread: thread.clone(),
        message: sent.clone(),
        text: "hello".into(),
        images: Vec::new(),
        create: None,
    });
    forge.settle_send(attempt, editor_core::SendSettlement::Accepted);
    let shown_at = conversation.clock().now();
    core.drain_with(|core, event| conversation.core_event(core, &event, true));
    conversation.finish_events(&core);
    let arrived = |conversation: &Conversation| {
        conversation
            .view
            .as_ref()
            .unwrap()
            .ui
            .get(&sent)
            .and_then(|ui| ui.arrived)
    };
    assert!(
        conversation
            .rows
            .iter()
            .any(|(row, _)| row.anchor() == Some(&sent)),
        "the accepted message shows before Forge streams it"
    );
    assert_eq!(
        arrived(&conversation),
        Some(shown_at),
        "the bubble starts arriving the moment it shows"
    );

    clock.advance(Duration::from_millis(120));
    let echoed = Arc::new(Item {
        id: sent.clone(),
        thread_id: thread,
        position: 2,
        seq: 2,
        run_id: None,
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind: ItemKind::UserMessage {
            text: "hello".into(),
            images: Vec::new(),
            steer: false,
            from_agent: None,
            sender: None,
        },
    });
    conversation.host_event(&core, &HostEvent::Item(echoed), true);
    conversation.finish_events(&core);
    assert_eq!(
        arrived(&conversation),
        Some(shown_at),
        "Forge's copy of the message does not restart the bubble's arrival"
    );
}
