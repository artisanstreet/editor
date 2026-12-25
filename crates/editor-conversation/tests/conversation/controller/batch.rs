use super::*;
use artisan_api::{Event, LiveCoverage, LiveTarget, Run, RunOutcome, RunState, Status, Usage};
use editor_core::Screen;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::items::{assistant_reply, item, read_tool, user_message};
use test_support::wait::{LIVENESS, wait_until};

const THREAD: &str = "busy";
const REPLY: &str = "The plan is in the second file.";

fn run(seq: Seq, state: RunState) -> Event {
    Event::Run {
        run: Run {
            config: None,
            id: RunId("turn".into()),
            thread_id: ThreadId(THREAD.into()),
            engine: artisan_api::EngineId::Claude,
            model: None,
            input_cutoff: 0,
            state,
            usage: Usage::default(),
            session_id: None,
            seq,
            started_at: 0,
            continuation: None,
            seat: artisan_api::Seat::Primary,
        },
    }
}

fn step(id: &str, position: Seq, seq: Seq, status: Status, kind: ItemKind) -> Event {
    let mut item = item(id, THREAD, position, kind);
    item.seq = seq;
    item.status = status;
    item.run_id = Some(RunId("turn".into()));
    Event::Item { item }
}

fn turn() -> Vec<Event> {
    let mut events = vec![
        run(1, RunState::Running),
        step("ask", 2, 2, Status::Done, user_message("Where is it?")),
    ];
    for tool in 0..12 {
        let id = format!("read-{tool}");
        let position = 3 + tool;
        events.push(step(
            &id,
            position,
            20 + tool,
            Status::Running,
            read_tool(format!("docs/{tool}.md")),
        ));
        events.push(step(
            &id,
            position,
            40 + tool,
            Status::Done,
            read_tool(format!("docs/{tool}.md")),
        ));
    }
    events.push(step("reply", 30, 60, Status::Running, assistant_reply("")));
    events.push(Event::Live {
        thread_id: ThreadId(THREAD.into()),
        target: LiveTarget::Text {
            item_id: ItemId("reply".into()),
        },
        text: REPLY.into(),
        append: false,
        coverage: LiveCoverage {
            start: 0,
            total: u64::try_from(REPLY.len()).expect("the reply fits in u64"),
        },
    });
    events.push(step("reply", 30, 61, Status::Done, assistant_reply(REPLY)));
    events.push(run(
        62,
        RunState::Finished {
            outcome: RunOutcome::Done,
            error: None,
            ended_at: 9,
        },
    ));
    events
}

struct Watching {
    stub: StubbedHost,
    conversation: Conversation,
}

impl Watching {
    fn open() -> Self {
        let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
        let thread = ThreadId(THREAD.into());
        stub.core.navigate(Screen::Thread {
            host: stub.host.clone(),
            thread: thread.clone(),
        });
        let mut conversation = Conversation::new(&stub.core);
        conversation.open_thread(&mut stub.core, stub.host.clone(), thread);
        Self { stub, conversation }
    }

    fn deliver(&mut self, events: Vec<Event>) {
        for event in events {
            self.stub.forge.publish(event);
        }
        self.stub.forge.publish(Event::Setting {
            key: "fence".into(),
            value: serde_json::json!(self.stub.forge.head()),
        });
        let mut delivered = Vec::new();
        wait_until("the events", LIVENESS, || {
            self.stub.core.drain_with(|_, event| delivered.push(event));
            delivered.iter().any(|event| {
                matches!(
                    event,
                    CoreEvent::Host {
                        event: HostEvent::Changed(HostChange::Settings),
                        ..
                    }
                )
            })
        });
        for event in &delivered {
            self.conversation
                .core_event(&mut self.stub.core, event, true);
        }
        self.conversation.finish_events(&self.stub.core);
    }

    fn rows(&self) -> Vec<Row> {
        self.conversation
            .rows
            .iter()
            .map(|(row, _)| row.clone())
            .collect()
    }
}

#[test]
fn a_whole_turn_in_one_drain_folds_once_into_the_rows_of_single_deliveries() {
    let mut single = Watching::open();
    for event in turn() {
        single.deliver(vec![event]);
    }
    assert!(!single.rows().is_empty(), "the turn shows");

    let mut batched = Watching::open();
    let before = batched.conversation.rows_epoch();
    batched.deliver(turn());
    assert_eq!(
        batched.conversation.rows_epoch(),
        before + 1,
        "one drain folds the transcript once"
    );
    assert_eq!(batched.rows(), single.rows());
    assert_eq!(*batched.conversation.runs, *single.conversation.runs);
}
