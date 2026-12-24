use aqua_core::Rect;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::collection_runtime::{CollectionViewport, FollowState};
use aqua_ui::virtualization::RowRange;
use artisan_api::{Item, ItemsPage, Run, RunOutcome, Seq, ThreadId};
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
    let mut tail = page(vec![step(3), reply.clone()], true);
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
        assert!(!conversation.view.as_ref().unwrap().viewport.in_flight);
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
    assert!(
        stub.forge
            .take("GET", "/threads/thread/transcript")
            .query()
            .unwrap()
            .contains("before=1")
    );
    assert_eq!(
        conversation
            .items()
            .map(|item| item.position)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
}

fn turn_entry(position: Seq, kind: artisan_api::ItemKind) -> Item {
    Item {
        run_id: Some("turn".into()),
        ..item(format!("step-{position}"), "thread", position, kind)
    }
}

fn finished_turn(outcome: RunOutcome, last: Seq) -> Run {
    use artisan_api::{EngineId, RunState, Seat, Usage};
    Run {
        id: "turn".into(),
        thread_id: "thread".into(),
        engine: EngineId::Codex,
        model: None,
        config: None,
        input_cutoff: 1,
        state: RunState::Finished {
            outcome,
            error: None,
            ended_at: 510,
        },
        usage: Usage::default(),
        session_id: None,
        seq: last + 1,
        started_at: 1,
        continuation: None,
        seat: Seat::Primary,
    }
}

fn toggle_work(conversation: &mut Conversation, stub: &StubbedHost, open: bool) {
    use editor_aqua::conversation::adapter::{Action, ScopedAction};
    use editor_aqua::conversation::stored::StoredConversation;
    let action = Action::ToggleWork {
        run: "turn".into(),
        open,
    };
    assert!(ScopedAction::new(conversation, action).unwrap().dispatch(
        conversation,
        &mut StoredConversation::default(),
        &stub.core,
        true,
        std::time::Instant::now(),
    ));
}

#[test]
fn closing_paged_work_restores_the_reply_without_another_scroll() {
    use artisan_api::WorkSpan;
    use test_support::items::{read_tool, user_message};

    let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut conversation = Conversation::new(&stub.core);
    let observations = TranscriptObservations::default();
    conversation.open_thread(&mut stub.core, stub.host.clone(), ThreadId::from("thread"));
    let reply = turn_entry(502, assistant_reply("Finished"));
    let reply_page = |first| ItemsPage {
        items: vec![reply.clone()],
        runs: Vec::new(),
        work: vec![WorkSpan {
            first,
            last: reply.position - 1,
            count: u32::try_from(reply.position - first).unwrap(),
            run_id: Some("turn".into()),
            worked: true,
        }],
        more: false,
    };
    let mut tail = reply_page(2);
    tail.items
        .insert(0, turn_entry(1, user_message("Check the results")));
    tail.runs.push(finished_turn(RunOutcome::Done, reply.seq));
    stub.forge
        .take("GET", "/threads/thread/transcript")
        .respond(tail);
    wait_until("the completed reply", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    toggle_work(&mut conversation, &stub, true);
    for first in [402, 302, 202, 102, 2] {
        observations.note_reader_direction(false);
        observe_short_thread(&mut conversation, &stub.core, &observations);
        let steps = (first..first + 100)
            .map(|position| turn_entry(position, read_tool("results.csv")))
            .collect();
        stub.forge
            .take("GET", "/threads/thread/work")
            .respond(ItemsPage {
                items: steps,
                work: Vec::new(),
                runs: Vec::new(),
                more: first > 2,
            });
        wait_until("the requested steps", LIVENESS, || {
            conversation.drain(&mut stub.core)
        });
    }
    let after = conversation.view.as_ref().unwrap().viewport.gap.unwrap();
    toggle_work(&mut conversation, &stub, false);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    assert!(conversation.view.as_ref().unwrap().viewport.in_flight);
    let request = stub.forge.take("GET", "/threads/thread/transcript");
    assert!(request.query().unwrap().contains(&format!("after={after}")));
    request.respond(reply_page(after + 1));
    wait_until("the restored answer", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    assert_eq!(
        conversation.rows.last().unwrap().0.anchor(),
        Some(&reply.id)
    );
}

#[test]
fn closing_unanswered_work_keeps_the_prompt_in_view() {
    use editor_aqua::conversation::viewport::Jump;
    use test_support::items::{read_tool, user_message};

    let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut conversation = Conversation::new(&stub.core);
    let observations = TranscriptObservations::default();
    conversation.open_thread(&mut stub.core, stub.host.clone(), ThreadId::from("thread"));
    let prompt = turn_entry(1, user_message("Check the results"));
    let page = |first| ItemsPage {
        items: (first..first + 40)
            .map(|position| match position {
                1 => prompt.clone(),
                _ => turn_entry(position, read_tool("results.csv")),
            })
            .collect(),
        runs: vec![finished_turn(RunOutcome::Interrupted, 501)],
        work: Vec::new(),
        more: true,
    };
    stub.forge
        .take("GET", "/threads/thread/transcript")
        .respond(page(462));
    wait_until("the interrupted work", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    conversation.jump(&stub.core, Jump::To(prompt.position));
    stub.forge
        .take("GET", "/threads/thread/transcript")
        .respond(page(1));
    wait_until("the prompt above the work", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    toggle_work(&mut conversation, &stub, false);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    let view = conversation.view.as_ref().unwrap();
    assert_eq!(view.viewport.gap, Some(40));
    assert!(!view.viewport.in_flight);
    assert_eq!(
        conversation.rows.first().unwrap().0.anchor(),
        Some(&prompt.id)
    );
}

#[test]
fn a_dense_tail_gets_a_bounded_buffer_and_one_more_page_per_upward_gesture() {
    use test_support::items::read_tool;

    let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut conversation = Conversation::new(&stub.core);
    let observations = TranscriptObservations::default();
    conversation.open_thread(&mut stub.core, stub.host.clone(), ThreadId::from("thread"));
    let page = |end: u64, limit: u64| ItemsPage {
        items: (end + 1 - limit..=end)
            .map(|index| item(format!("step-{index}"), "thread", index, read_tool("file")))
            .collect(),
        runs: Vec::new(),
        work: Vec::new(),
        more: true,
    };
    for (end, limit) in [(1000, 40), (960, 200)] {
        let request = stub.forge.take("GET", "/threads/thread/transcript");
        assert!(request.query().unwrap().contains(&format!("limit={limit}")));
        if end < 1000 {
            assert!(
                request
                    .query()
                    .unwrap()
                    .contains(&format!("before={}", end + 1))
            );
        }
        request.respond(page(end, limit));
        wait_until("the next part of the tail", LIVENESS, || {
            conversation.drain(&mut stub.core)
        });
        observe_short_thread(&mut conversation, &stub.core, &observations);
    }
    for _ in 0..10 {
        observe_short_thread(&mut conversation, &stub.core, &observations);
    }
    let view = conversation.view.as_ref().unwrap();
    assert_eq!(view.viewport.oldest, Some(761));
    assert!(view.viewport.state().is_following());
    assert!(!view.viewport.in_flight);
    observations.note_reader_direction(false);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    let request = stub.forge.take("GET", "/threads/thread/transcript");
    assert!(request.query().unwrap().contains("before=761"));
    request.respond(page(760, 100));
    wait_until("the requested history", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    for _ in 0..12 {
        observations.note_wheel_glide();
        observe_short_thread(&mut conversation, &stub.core, &observations);
    }
    let view = conversation.view.as_ref().unwrap();
    assert_eq!(view.viewport.oldest, Some(661));
    assert!(!view.viewport.state().is_following());
    assert!(!view.viewport.in_flight);
    for end in [660, 560, 460, 360] {
        observations.note_reader_direction(false);
        observe_short_thread(&mut conversation, &stub.core, &observations);
        let request = stub.forge.take("GET", "/threads/thread/transcript");
        assert!(
            request
                .query()
                .unwrap()
                .contains(&format!("before={}", end + 1))
        );
        request.respond(page(end, 100));
        wait_until("more of the folded group", LIVENESS, || {
            conversation.drain(&mut stub.core)
        });
        let view = conversation.view.as_ref().unwrap();
        assert_eq!(view.viewport.oldest, Some(end - 99));
        if end == 660 {
            assert!(
                view.items.contains_key(&1000),
                "the already visible group stays intact while its prefix loads"
            );
        }
        assert!(view.items.len() <= 500);
    }
    assert!(conversation.view.as_ref().unwrap().viewport.gap.is_some());
}

#[test]
fn paging_through_packed_work_keeps_the_newest_visible_group_whole() {
    use artisan_api::ItemKind;
    use test_support::items::read_tool;

    let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut conversation = Conversation::new(&stub.core);
    let observations = TranscriptObservations::default();
    conversation.open_thread(&mut stub.core, stub.host.clone(), ThreadId::from("thread"));
    let newest = 14 * 188 + 94;
    let mut end = newest;
    for count in [40, 200].into_iter().chain([100; 21]) {
        if count == 100 {
            conversation.landing = None;
            observations.note_reader_direction(false);
            observe_short_thread(&mut conversation, &stub.core, &observations);
        }
        let request = stub.forge.take("GET", "/threads/thread/transcript");
        assert!(request.query().unwrap().contains(&format!("limit={count}")));
        request.respond(ItemsPage {
            items: (end + 1 - count..=end)
                .map(|seq| {
                    let kind = if seq % 188 == 0 {
                        ItemKind::Compaction {
                            summary: None,
                            tokens_before: None,
                            tokens_after: None,
                            switch: None,
                        }
                    } else {
                        read_tool("file")
                    };
                    item(format!("step-{seq}"), "thread", seq, kind)
                })
                .collect(),
            runs: Vec::new(),
            work: Vec::new(),
            more: true,
        });
        wait_until("a page of grouped work", LIVENESS, || {
            conversation.drain(&mut stub.core)
        });
        observe_short_thread(&mut conversation, &stub.core, &observations);
        let view = conversation.view.as_ref().unwrap();
        assert_eq!(view.viewport.oldest, Some(end + 1 - count));
        assert_eq!(view.viewport.gap, None, "all rows still fit at {end}");
        assert!(view.items.len() <= 500);
        assert_eq!(view.items.keys().next_back(), Some(&newest));
        end -= count;
    }
}

#[test]
fn scrolling_down_from_a_jump_restores_live_text_without_rebuilding_for_hidden_updates() {
    use artisan_api::{Event, LiveCoverage, LiveTarget, Status};
    use editor_aqua::conversation::adapter::row_model;
    use editor_aqua::core::{CoreEvent, HostEvent};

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
    let previous = conversation.rows_epoch();
    let target = LiveTarget::Text {
        item_id: "reply-51".into(),
    };
    stub.forge.publish(Event::Live {
        thread_id: "thread".into(),
        target: target.clone(),
        text: "New text".into(),
        append: false,
        coverage: LiveCoverage { start: 0, total: 8 },
    });
    wait_until("the live update beyond the gap", LIVENESS, || {
        let mut seen = false;
        stub.core.drain_with(|core, event| {
            if matches!(&event, CoreEvent::Host { event: HostEvent::Live { target: arrived, .. }, .. } if arrived == &target) {
                seen = true;
                conversation.core_event(core, &event, true);
            }
        });
        conversation.finish_events(&stub.core);
        seen
    });
    assert_eq!(conversation.rows_epoch(), previous);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    assert!(!conversation.view.as_ref().unwrap().viewport.in_flight);
    observations.note_reader_direction(false);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    assert!(!conversation.view.as_ref().unwrap().viewport.in_flight);
    observations.note_reader_direction(true);
    observe_short_thread(&mut conversation, &stub.core, &observations);
    let newer = stub.forge.take("GET", "/threads/thread/transcript");
    assert!(newer.query().unwrap().contains("after=50"));
    let mut next = message(51);
    next.items[0].status = Status::Running;
    newer.respond(next);
    wait_until("the following reply", LIVENESS, || {
        conversation.drain(&mut stub.core)
    });
    assert!(conversation.view.as_ref().unwrap().viewport.gap.is_none());
    let row = row_model(&conversation, conversation.rows.len() - 1, None).unwrap();
    assert_eq!(row.live[&target].to_string(), "New text");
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
