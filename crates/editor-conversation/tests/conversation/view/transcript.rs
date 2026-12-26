use crate::conversation::fold::Row;
use crate::conversation::presentation::MarkdownOwners;
use crate::conversation::view::transcript::{RowSnapshot, TranscriptObservations};
use aqua_core::Rect;
use aqua_text::document::SelectionDocumentId;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const FRAMES: u16 = 1_000;

fn divider(active: &Rc<Cell<bool>>) -> RowSnapshot {
    RowSnapshot {
        row: Row::Unread,
        version: 1,
        end: 0.0,
        item_seq: None,
        source: None,
        active: Rc::clone(active),
        revealed: true,
        preparing: false,
        reveal_ready: None,
        live: None,
        stored: None,
    }
}

#[test]
fn a_transcript_whose_frames_never_complete_keeps_one_observation_per_row() {
    let observations = TranscriptObservations::default();
    let markdown = Rc::new(RefCell::new(MarkdownOwners::new(SelectionDocumentId(1))));
    let active = Rc::new(Cell::new(true));
    for frame in 0..FRAMES {
        let (height, painted) = observations.callbacks(divider(&active), Rc::clone(&markdown));
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            w: 600.0,
            h: 20.0 + f32::from(frame),
        };
        height(bounds);
        painted(bounds);
    }

    let events = observations.drain();
    let heights: Vec<f32> = events.heights.iter().map(|seen| seen.height).collect();
    assert_eq!(
        heights,
        vec![20.0 + f32::from(FRAMES - 1)],
        "a row laid out again while hidden keeps only its latest height"
    );
    let painted: Vec<f32> = events.painted.iter().map(|seen| seen.bounds.h).collect();
    assert_eq!(
        painted,
        vec![20.0 + f32::from(FRAMES - 1)],
        "a row painted again while hidden keeps only its latest paint"
    );
}

fn open_tail(
    stub: &mut test_support::editor::core::StubbedHost,
) -> crate::conversation::controller::Conversation {
    use crate::conversation::controller::Conversation;
    use test_support::items::{assistant_reply, item};
    use test_support::wait::{LIVENESS, wait_until};

    let mut conversation = Conversation::new(&stub.core);
    conversation.open_thread(
        &mut stub.core,
        stub.host.clone(),
        artisan_api::ThreadId::from("thread"),
    );
    stub.forge
        .take("GET", "/threads/thread/transcript")
        .respond(artisan_api::ItemsPage {
            items: (201..=240)
                .map(|index| {
                    item(
                        format!("reply-{index}"),
                        "thread",
                        index,
                        assistant_reply(format!("Reply {index}")),
                    )
                })
                .collect(),
            runs: Vec::new(),
            work: Vec::new(),
            more: true,
        });
    wait_until("the tail", LIVENESS, || conversation.drain(&mut stub.core));
    conversation
}

#[test]
fn a_queued_layout_keeps_its_order_until_the_next_refresh_reorders_the_same_replies() {
    use crate::conversation::controller::Conversation;
    use crate::conversation::view::transcript::{layout_batched_list, row_key_hash};
    use aqua_ui::collection::BatchedCollectionRow;
    use aqua_ui::element::Container;
    use aqua_ui::style::Length;
    use test_support::editor::core::StubbedHost;
    use test_support::editor::forge::empty_state;
    use test_support::editor::ui::mounted;

    let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut conversation = open_tail(&mut stub);
    let first = conversation.rows[1].0.key();
    let second = conversation.rows[2].0.key();
    let list = |conversation: &Conversation| {
        layout_batched_list(
            conversation,
            24.0,
            Rc::new(|_, _, _| {
                Ok(BatchedCollectionRow {
                    element: Container::column().height(Length::Px(24.0)).build(),
                    batches: Vec::new(),
                })
            }),
            Rc::new(|_, _| Some(1)),
            Rc::new(|_| {}),
            Rc::new(|_, _| 24.0),
        )
    };
    let top = |app: &aqua::UiApp, key| {
        let node = app.tree().last_node_with_key(row_key_hash(key)).unwrap();
        app.tree().pre_transform_rect(node).unwrap().y
    };
    let queued = list(&conversation);
    conversation.rows.make_mut().swap(1, 2);
    let mut app = mounted(800.0, 600.0, queued);
    app.build_frame().unwrap();
    assert!(top(&app, &first) < top(&app, &second));
    app.refresh(vec![list(&conversation)]).unwrap();
    app.build_frame().unwrap();
    assert!(top(&app, &second) < top(&app, &first));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the landing is followed from its first row to the last paint"
)]
fn an_expired_landing_stays_hidden_until_the_current_row_is_ready_and_stable() {
    use crate::conversation::controller::Conversation;
    use crate::conversation::presentation::PresentationScope;
    use aqua_ui::collection_runtime::{CollectionViewport, FollowState};
    use aqua_ui::element::Container;
    use aqua_ui::virtualization::RowRange;
    use test_support::clock::ManualClock;
    use test_support::editor::core::StubbedHost;
    use test_support::editor::forge::empty_state;
    use test_support::items::{assistant_reply, item};

    let clock = ManualClock::starting_at(1_700_000_000_000);
    let mut stub = StubbedHost::start_with_clock(empty_state(), axum::Router::new(), clock.clock());
    let mut conversation = open_tail(&mut stub);
    let scope = PresentationScope::capture(&conversation, &stub.core).unwrap();
    let (row, version) = conversation.rows.last().unwrap().clone();
    let clip = Rect {
        x: 0.0,
        y: 0.0,
        w: 600.0,
        h: 400.0,
    };
    let mount = |height| {
        test_support::editor::ui::mounted(
            clip.w,
            clip.h,
            Container::column()
                .width(aqua_ui::style::Length::Px(clip.w))
                .height(aqua_ui::style::Length::Px(height))
                .build()
                .with_key(format!("{:?}", row.key())),
        )
    };
    let visible = RowRange {
        start: conversation.rows.len() - 1,
        end: conversation.rows.len(),
    };
    let viewport = CollectionViewport {
        visible,
        mounted: visible,
        scroll_y: 128.0,
        viewport_height: clip.h,
        distance_from_start: 128.0,
        distance_from_end: 0.0,
        follow_state: FollowState::Tail { is_following: true },
    };
    let observations = TranscriptObservations::default();
    let markdown = Rc::new(RefCell::new(MarkdownOwners::new(SelectionDocumentId(1))));
    let paint = |version, preparing| {
        let snapshot = RowSnapshot {
            row: row.clone(),
            version,
            preparing,
            ..divider(&Rc::new(Cell::new(true)))
        };
        let (_, painted) = observations.callbacks(snapshot, Rc::clone(&markdown));
        painted(clip);
    };
    let observe = |conversation: &mut Conversation, core: &editor_core::Core, app: &aqua::UiApp| {
        observations
            .observe_viewport(conversation, core, app, &scope, viewport, clip)
            .unwrap()
    };
    clock.advance(std::time::Duration::from_secs(60));
    assert!(conversation.expire_landing());
    let empty = mount(0.0);
    paint(version, false);
    assert!(!observe(&mut conversation, &stub.core, &empty));
    let app = mount(80.0);
    paint(version, true);
    for _ in 0..3 {
        observe(&mut conversation, &stub.core, &app);
        assert!(conversation.is_landing());
    }
    paint(version.wrapping_sub(1), false);
    assert!(!observe(&mut conversation, &stub.core, &app));
    assert!(conversation.is_landing());
    paint(version, false);
    assert!(observe(&mut conversation, &stub.core, &app));
    assert!(conversation.is_landing());
    assert!(!conversation.view.as_ref().unwrap().viewport.in_flight);
    let resized = mount(96.0);
    assert!(observe(&mut conversation, &stub.core, &resized));
    assert!(conversation.is_landing());
    let mut update = item("reply-240", "thread", 241, assistant_reply("More text"));
    update.position = 240;
    conversation.core_event(
        &mut stub.core,
        &editor_core::CoreEvent::Host {
            host: stub.host.clone(),
            event: editor_core::HostEvent::Item(update.into()),
        },
        true,
    );
    conversation.finish_events(&stub.core);
    let current = conversation.rows.last().unwrap().1;
    assert_ne!(version, current);
    paint(current, false);
    assert!(!observe(&mut conversation, &stub.core, &resized));
    assert!(!conversation.is_landing());
    assert!(conversation.view.as_ref().unwrap().viewport.in_flight);
    let buffer = stub.forge.take("GET", "/threads/thread/transcript");
    assert!(buffer.query().unwrap().contains("before=201"));
}
