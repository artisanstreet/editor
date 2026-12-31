use super::reset_tests::fixture_at;
use super::*;
use crate::conversation::viewport::State;
use artisan_api::{Status, TextContent};

fn item(id: &str, position: Seq, parent: Option<&str>, kind: ItemKind) -> Item {
    Item {
        id: ItemId(id.into()),
        thread_id: ThreadId("thread".into()),
        position,
        seq: 1,
        run_id: None,
        parent_id: parent.map(|parent| ItemId(parent.into())),
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind,
    }
}

fn agent() -> Item {
    item(
        "agent",
        1,
        None,
        ItemKind::Agent {
            name: None,
            description: TextContent::Inline("Survey the renderer".into()),
            prompt: Some(TextContent::Inline("A long task. ".repeat(200))),
            agent_id: None,
            context_used: None,
            model: None,
            background: false,
            result: None,
            label: None,
            engine: None,
            thread: None,
            machine: None,
        },
    )
}

fn step(position: Seq) -> Item {
    item(
        &format!("step-{position}"),
        position,
        Some("agent"),
        ItemKind::AssistantMessage {
            text: TextContent::Inline(format!("Step {position}")),
            phase: artisan_api::Phase::Final,
        },
    )
}

fn deliver(conversation: &mut Conversation, core: &mut Core, completion: Completion) {
    runtime()
        .block_on(conversation.delivery.sender().send(completion))
        .unwrap();
    conversation.drain(core);
}

fn origin(conversation: &Conversation) -> Origin {
    Origin {
        host: conversation.open.as_ref().unwrap().0.clone(),
        instance: conversation.host_instance.unwrap(),
        generation: conversation.generation,
    }
}

fn page(items: Vec<Item>) -> ItemsPage {
    ItemsPage {
        items,
        runs: Vec::new(),
        more: false,
        work: Vec::new(),
    }
}

#[test]
fn scrolling_up_into_a_subagent_task_stops_following_the_tail() {
    let (_directory, _listener, mut core, mut conversation) =
        fixture_at(editor_core::Clock::system());
    let thread = origin(&conversation);
    deliver(
        &mut conversation,
        &mut core,
        Completion::Page {
            validated: None,
            origin: thread,
            fetch: Fetch::Tail,
            asked: Instant::now(),
            result: Ok(page(vec![agent(), step(2), step(3)])),
        },
    );

    conversation.open_agent(&core, Some(ItemId("agent".into())));
    let scoped = origin(&conversation);
    let effects = vec![Effect::Fetch(Fetch::Tail)];
    deliver(
        &mut conversation,
        &mut core,
        Completion::Agent {
            origin: scoped.clone(),
            context: BTreeMap::from([(ItemId("agent".into()), Arc::new(agent()))]),
            error: None,
            effects,
        },
    );
    deliver(
        &mut conversation,
        &mut core,
        Completion::Page {
            validated: None,
            origin: scoped,
            fetch: Fetch::Tail,
            asked: Instant::now(),
            result: Ok(page(vec![step(2), step(3)])),
        },
    );
    assert_eq!(
        conversation.rows.first().and_then(|(row, _)| row.anchor()),
        Some(&ItemId("agent".into()))
    );
    assert!(
        conversation
            .view
            .as_ref()
            .unwrap()
            .viewport
            .state()
            .is_following()
    );

    if let Some(input) = super::super::scroll::scrolled(&conversation, 0..1, false) {
        conversation.viewport(&core, input);
    }

    assert_eq!(
        conversation.view.as_ref().unwrap().viewport.state(),
        &State::Reading {
            anchor: 2,
            through: 2
        }
    );
}
