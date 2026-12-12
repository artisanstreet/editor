use aqua_core::Rect;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::collection_runtime::{CollectionViewport, FollowState};
use aqua_ui::virtualization::RowRange;
use artisan_api::{ItemsPage, ThreadId};
use editor_aqua::conversation::controller::Conversation;
use editor_aqua::conversation::presentation::PresentationScope;
use editor_aqua::conversation::view::transcript::TranscriptObservations;
use editor_aqua::conversation::viewport::Input;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::items::{assistant_reply, item};
use test_support::wait::{LIVENESS, wait_until};

fn observe_short_thread(
    conversation: &mut Conversation,
    core: &editor_aqua::core::Core,
    observations: &TranscriptObservations,
) {
    let scope = PresentationScope::capture(conversation, core).unwrap();
    let app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    let rows = RowRange {
        start: 0,
        end: conversation.rows.len(),
    };
    observations
        .observe_viewport(
            conversation,
            core,
            &app,
            &scope,
            CollectionViewport {
                visible: rows,
                mounted: rows,
                scroll_y: 0.0,
                viewport_height: 600.0,
                distance_from_start: 0.0,
                distance_from_end: 0.0,
                follow_state: FollowState::Tail { is_following: true },
            },
            Rect {
                x: 0.0,
                y: 0.0,
                w: 800.0,
                h: 600.0,
            },
        )
        .unwrap();
}

#[cfg(feature = "qualification")]
#[test]
fn scrolling_into_partial_work_loads_one_page_at_a_time_and_keeps_the_reply() {
    use artisan_api::WorkSpan;
    use test_support::items::read_tool;

    let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut conversation = Conversation::new(&stub.core);
    let observations = TranscriptObservations::default();
    conversation.open_thread(&mut stub.core, stub.host.clone(), ThreadId::from("thread"));
    let step = |index| item(format!("step-{index}"), "thread", index, read_tool("file"));
    let page = |items, more| ItemsPage {
        items,
        more,
        runs: Vec::new(),
        work: Vec::new(),
    };
    let reply = item("reply", "thread", 4, assistant_reply("Done."));
    let mut tail = page(vec![step(3), reply.clone()], false);
    tail.work.push(WorkSpan {
        first: 1,
        last: 2,
        count: 2,
        run_id: None,
        worked: true,
    });
    stub.forge
        .take("GET", "/threads/thread/transcript")
        .respond(tail);
    wait_until("the newest work and the reply", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    for earlier in [2, 1] {
        observe_short_thread(&mut conversation, &stub.core, &observations);
        assert!(!conversation.work_in_flight());
        assert_eq!(
            conversation.rows.last().unwrap().0.anchor(),
            Some(&reply.id)
        );
        observations.note_reader_direction(false);
        observe_short_thread(&mut conversation, &stub.core, &observations);
        let request = stub.forge.take("GET", "/threads/thread/work");
        assert!(
            request
                .query()
                .unwrap()
                .contains(&format!("before={}", earlier + 1))
        );
        request.respond(page(vec![step(earlier)], earlier > 1));
        wait_until("the earlier step", LIVENESS, || {
            conversation.drain(&mut stub.core)
        });
    }
    observations.note_reader_direction(false);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    assert!(!conversation.work_in_flight());
    assert_eq!(
        conversation
            .items()
            .map(|item| item.position)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
}

#[test]
fn scrolling_down_from_a_jump_loads_the_messages_after_the_gap() {
    let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut conversation = Conversation::new(&stub.core);
    let observations = TranscriptObservations::default();
    conversation.open_thread(&mut stub.core, stub.host.clone(), ThreadId::from("thread"));
    let message = |seq| ItemsPage {
        items: vec![item(
            format!("reply-{seq}"),
            "thread",
            seq,
            assistant_reply("Reply"),
        )],
        runs: Vec::new(),
        work: Vec::new(),
        more: false,
    };
    stub.forge
        .take("GET", "/threads/thread/transcript")
        .respond(message(50));
    wait_until("the first page", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    conversation.viewport(
        &stub.core,
        Input::ScrolledAway {
            anchor: 50,
            through: 50,
        },
    );
    conversation.viewport(&stub.core, Input::EvictedNewer { last: 50 });
    observe_short_thread(&mut conversation, &stub.core, &observations);
    assert!(!conversation.view.as_ref().unwrap().viewport.in_flight);
    observations.note_reader_direction(false);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    assert!(!conversation.view.as_ref().unwrap().viewport.in_flight);
    observations.note_reader_direction(true);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    let newer = stub.forge.take("GET", "/threads/thread/transcript");
    assert!(newer.query().unwrap().contains("after=50"));
    newer.respond(message(51));
    wait_until("the following reply", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    assert!(conversation.view.as_ref().unwrap().viewport.gap.is_none());
    assert_eq!(
        conversation
            .rows
            .last()
            .unwrap()
            .0
            .anchor()
            .unwrap()
            .as_str(),
        "reply-51"
    );
}
