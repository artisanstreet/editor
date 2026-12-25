use crate::conversation::adapter::row_model;
use crate::conversation::controller::Conversation;
use crate::conversation::fold::Row;
use crate::conversation::view::factory::row_settles_statically;
use artisan_api::{
    EngineId, Event, LiveCoverage, LiveTarget, Run, RunId, RunState, ThreadId, Usage,
};
use editor_core::{CoreEvent, HostEvent, Screen};
use std::time::Instant;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::items::{item, read_tool, user_message};
use test_support::wait::{LIVENESS, wait_until};

const THOUGHT: &str = "Weighing which file to open next";

#[test]
fn a_finished_tool_settles_while_its_turn_is_still_thinking() {
    let StubbedHost {
        mut core,
        forge,
        host,
        directory: _directory,
    } = StubbedHost::start(empty_state(), axum::Router::new());
    let thread = ThreadId("thinking-thread".into());
    let run_id = RunId("thinking-run".into());
    core.navigate(Screen::Thread {
        host: host.clone(),
        thread: thread.clone(),
    });
    let mut conversation = Conversation::new(&core);
    conversation.open_thread(&mut core, host, thread.clone());
    forge.publish(Event::Run {
        run: Run {
            config: None,
            id: run_id.clone(),
            thread_id: thread.clone(),
            engine: EngineId::Claude,
            model: None,
            input_cutoff: 0,
            state: RunState::Running,
            usage: Usage::default(),
            session_id: None,
            seq: 1,
            started_at: 0,
            continuation: None,
            seat: artisan_api::Seat::Primary,
        },
    });
    forge.publish(Event::Item {
        item: item("ask", thread.clone(), 1, user_message("Where is the plan?")),
    });
    let mut read = item("read", thread.clone(), 2, read_tool("docs/plan.md"));
    read.run_id = Some(run_id.clone());
    forge.publish(Event::Item { item: read });
    let target = LiveTarget::Reasoning {
        run_id: run_id.clone(),
    };
    forge.publish(Event::Live {
        thread_id: thread,
        target: target.clone(),
        text: THOUGHT.into(),
        append: false,
        coverage: LiveCoverage {
            start: 0,
            total: u64::try_from(THOUGHT.len()).expect("the thought fits in u64"),
        },
    });
    wait_until("the streamed reasoning", LIVENESS, || {
        let mut streamed = false;
        core.drain_with(|core, event| {
            streamed |= matches!(&event, CoreEvent::Host { event: HostEvent::Live { target: actual, .. }, .. } if actual == &target);
            conversation.core_event(core, &event, false);
        });
        conversation.finish_events(&core);
        streamed
    });

    let models: Vec<_> = (0..conversation.rows.len())
        .filter_map(|index| row_model(&conversation, index, None))
        .collect();
    let tool = models
        .iter()
        .find(|model| matches!(model.row.semantic(), Row::Chain { .. }))
        .expect("the finished read shows as a tool row");
    assert!(
        tool.live.is_empty() && row_settles_statically(tool, Instant::now()),
        "the finished read stops rebuilding while the turn thinks: {:?}",
        tool.live.keys().collect::<Vec<_>>()
    );
    let status = models
        .iter()
        .find(|model| matches!(model.row.semantic(), Row::Status(run) if run == &run_id))
        .expect("the thinking turn shows its status row");
    assert!(
        status.live.contains_key(&target),
        "the status row still streams the reasoning"
    );
}
