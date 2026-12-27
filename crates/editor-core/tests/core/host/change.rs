use artisan_api::{
    EditTotals, Event, InspectorSummary, Item, ItemKind, Run, RunOutcome, RunState, Seq, State,
    Status, Thread, ThreadEdits, ThreadId, ThreadQuestionnaire, ThreadsPage, ToolKind,
};
use axum::http::StatusCode;
use editor_core::{
    CoreEvent, HostChange, HostEvent, Screen, SummaryChange, ThreadChange, ThreadPageDirection,
};
use std::time::{Duration, Instant};
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;

const THREAD: &str = "chat";
const SUMMARY: &str = "/threads/chat/inspector";

fn chat() -> ThreadId {
    ThreadId(THREAD.into())
}

fn listed(edit: impl FnOnce(&mut Thread)) -> Thread {
    let mut thread = serde_json::from_value(serde_json::json!({
        "id": THREAD,
        "project_id": "project",
        "title": "Water",
        "config": {"engine": "claude"},
        "activity_seq": 1,
        "read_seq": 0,
        "seq": 1,
        "created_at": 0,
        "updated_at": 0,
        "archived": false,
    }))
    .expect("thread");
    edit(&mut thread);
    thread
}

fn run(edit: impl FnOnce(&mut Run)) -> Run {
    let mut run = Run {
        config: None,
        id: "run".into(),
        thread_id: chat(),
        engine: artisan_api::EngineId::Claude,
        model: None,
        input_cutoff: 0,
        state: RunState::Running,
        usage: artisan_api::Usage::default(),
        session_id: None,
        seq: 1,
        started_at: 0,
        continuation: None,
        seat: artisan_api::Seat::default(),
    };
    edit(&mut run);
    run
}

fn item(id: &str, seq: Seq, kind: ItemKind) -> Item {
    Item {
        id: id.into(),
        thread_id: chat(),
        position: seq,
        seq,
        run_id: Some("run".into()),
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind,
    }
}

fn tool(tool: ToolKind) -> ItemKind {
    ItemKind::Tool {
        tool,
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    }
}

fn read() -> ItemKind {
    tool(ToolKind::Read {
        path: "a.rs".into(),
        range: None,
    })
}

fn shell(status: Status) -> Item {
    Item {
        status,
        ..item(
            "shell",
            5,
            tool(ToolKind::Shell {
                command: "cargo test".into(),
                cwd: None,
                background: false,
                watch: false,
            }),
        )
    }
}

fn finished(seq: Seq) -> Run {
    run(|run| {
        run.seq = seq;
        run.state = RunState::Finished {
            outcome: RunOutcome::Done,
            error: None,
            ended_at: 1,
        };
    })
}

fn edited(id: &str) -> Event {
    Event::Item {
        item: item(
            id,
            1,
            tool(ToolKind::Edit {
                changes: Vec::new().into(),
            }),
        ),
    }
}

fn asking(id: &str) -> Event {
    Event::Item {
        item: Item {
            status: Status::AwaitingUser,
            ..item(
                id,
                1,
                ItemKind::Question {
                    blocking: true,
                    questions: Vec::new().into(),
                    answers: None,
                    answer_text: None,
                },
            )
        },
    }
}

fn problem(stubbed: &StubbedHost) -> bool {
    stubbed
        .host()
        .thread_summary(&chat())
        .is_some_and(|summary| summary.error.is_some())
}

fn working() -> StubbedHost {
    StubbedHost::start(
        State {
            threads: vec![listed(|_| {})],
            runs: vec![run(|_| {})],
            ..empty_state()
        },
        axum::Router::new(),
    )
}

fn deliver(
    stubbed: &mut StubbedHost,
    what: &str,
    mut last: impl FnMut(&HostEvent) -> bool,
) -> Vec<HostEvent> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut delivered = Vec::new();
    loop {
        stubbed.core.drain_with(|_, event| {
            if let CoreEvent::Host { event, .. } = event {
                delivered.push(event);
            }
        });
        if delivered.iter().any(&mut last) {
            return delivered;
        }
        assert!(Instant::now() < deadline, "{what} never arrived");
        std::thread::park_timeout(Duration::from_millis(1));
    }
}

fn thread_changes(stubbed: &mut StubbedHost, events: Vec<Event>) -> Vec<ThreadChange> {
    for event in events {
        stubbed.forge.publish(event);
    }
    stubbed.forge.publish(Event::Setting {
        key: "fence".into(),
        value: serde_json::json!(stubbed.forge.head()),
    });
    let delivered = deliver(stubbed, "the setting after the events", |event| {
        matches!(event, HostEvent::Changed(HostChange::Settings))
    });
    changes_in(delivered)
}

fn list_threads(stubbed: &mut StubbedHost, page: ThreadsPage) -> Vec<ThreadChange> {
    let listed = |event: &HostEvent| matches!(event, HostEvent::Changed(HostChange::Threads));
    stubbed
        .host_mut()
        .load_threads(false, ThreadPageDirection::Latest);
    deliver(stubbed, "the page starting to load", listed);
    stubbed.take("GET", "/threads").respond(page);
    let delivered = deliver(stubbed, "the page", listed);
    changes_in(delivered)
}

fn changes_in(delivered: Vec<HostEvent>) -> Vec<ThreadChange> {
    delivered
        .into_iter()
        .filter_map(|event| match event {
            HostEvent::ThreadChanged { thread_id, change } => {
                assert_eq!(thread_id, chat(), "only the open thread changes");
                Some(change)
            }
            HostEvent::Item(_)
            | HostEvent::Changed(_)
            | HostEvent::Live { .. }
            | HostEvent::ImagesChanged
            | HostEvent::Reset
            | HostEvent::EngineInstall { .. }
            | HostEvent::ThreadSummaryChanged { .. }
            | HostEvent::WslDistro { .. }
            | HostEvent::EditorCall { .. } => None,
        })
        .collect()
}

#[test]
fn a_thread_update_reports_the_fields_that_really_changed() {
    let mut stubbed = working();
    for (what, event, expected) in [
        (
            "the same thread under a newer revision",
            Event::Thread {
                thread: listed(|thread| thread.seq = 2),
            },
            vec![],
        ),
        (
            "a rename",
            Event::Thread {
                thread: listed(|thread| {
                    thread.seq = 3;
                    thread.title = Some("Fire".into());
                }),
            },
            vec![ThreadChange::Title],
        ),
        (
            "an archive that also moves the thread",
            Event::Thread {
                thread: listed(|thread| {
                    thread.seq = 4;
                    thread.title = Some("Fire".into());
                    thread.project_id = "elsewhere".into();
                    thread.archived = true;
                }),
            },
            vec![ThreadChange::Project, ThreadChange::Archived],
        ),
        (
            "more tokens on the running turn",
            Event::Run {
                run: run(|run| {
                    run.seq = 5;
                    run.usage.output = 12;
                }),
            },
            vec![ThreadChange::Usage],
        ),
        (
            "the first tool that holds the turn",
            Event::Item {
                item: shell(Status::Running),
            },
            vec![ThreadChange::Tools],
        ),
        (
            "another tool beside it",
            Event::Item {
                item: Item {
                    status: Status::Running,
                    ..item("reading", 6, read())
                },
            },
            vec![],
        ),
        (
            "the first tool asking the user",
            Event::Item {
                item: shell(Status::AwaitingUser),
            },
            vec![ThreadChange::Waiting],
        ),
    ] {
        assert_eq!(
            thread_changes(&mut stubbed, vec![event]),
            expected,
            "{what}"
        );
    }
}

#[test]
fn saving_the_sidebar_tells_nobody() {
    let mut stubbed = working();
    let saved = stubbed.directory.path().join("snapshots/stub-forge.json");
    test_support::wait::wait_until("the first save", Duration::from_secs(10), || {
        std::fs::read_to_string(&saved).is_ok_and(|text| text.starts_with('"'))
    });
    let before = std::fs::read_to_string(&saved).expect("read the saved sidebar");
    stubbed.forge.publish(Event::Thread {
        thread: listed(|thread| {
            thread.seq = 2;
            thread.title = Some("Fire".into());
        }),
    });
    deliver(&mut stubbed, "the rename", |event| {
        matches!(
            event,
            HostEvent::ThreadChanged {
                change: ThreadChange::Title,
                ..
            }
        )
    });
    let revision = stubbed.core.state_revision();
    let mut heard = Vec::new();
    test_support::wait::wait_until("the rename reaches disk", Duration::from_secs(10), || {
        stubbed.core.drain_with(|_, event| heard.push(event));
        std::fs::read_to_string(&saved).is_ok_and(|text| text != before)
    });
    assert!(heard.is_empty(), "the save reported {heard:?}");
    assert_eq!(
        stubbed.core.state_revision(),
        revision,
        "a save is not a reason to compare every list again"
    );
}

#[test]
fn a_running_tool_shows_in_the_summary_without_asking_forge_again() {
    let mut stubbed = working();
    stubbed.host_mut().observe_thread(Some(chat()));
    stubbed
        .take("GET", SUMMARY)
        .respond(InspectorSummary::default());
    deliver(&mut stubbed, "the first summary", |event| {
        matches!(event, HostEvent::ThreadSummaryChanged { .. })
    });
    let terminals = |stubbed: &StubbedHost| {
        stubbed
            .host()
            .thread_summary(&chat())
            .and_then(|summary| summary.value.as_ref())
            .expect("the summary is shown")
            .terminals
            .len()
    };
    for (status, shown) in [(Status::Running, 1), (Status::Done, 0)] {
        stubbed.forge.publish(Event::Item {
            item: shell(status),
        });
        deliver(&mut stubbed, "the tool", |event| {
            matches!(
                event,
                HostEvent::ThreadSummaryChanged {
                    change: SummaryChange::Work,
                    ..
                }
            )
        });
        assert_eq!(terminals(&stubbed), shown);
    }
    for _ in 0..20 {
        stubbed.forge.publish(Event::Item {
            item: item("reading", 9, read()),
        });
    }
    stubbed.apply_published();
    assert!(
        !stubbed.forge.asked("GET", SUMMARY),
        "tool events never refetch the summary"
    );
}

#[test]
fn a_turn_that_ends_in_a_page_of_the_list_is_announced_exactly_once() {
    let mut stubbed = working();
    let page = ThreadsPage {
        threads: vec![listed(|_| {})],
        runs: vec![finished(40)],
        next: None,
        newer: false,
    };
    assert_eq!(list_threads(&mut stubbed, page), [ThreadChange::Run]);
    assert_eq!(
        thread_changes(&mut stubbed, vec![Event::Run { run: finished(40) }]),
        [],
        "the event only repeats what the page already said"
    );
}

#[test]
fn an_open_thread_that_the_list_delivers_before_its_own_lookup_is_announced() {
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    stubbed.core.navigate(Screen::Thread {
        host: stubbed.host.clone(),
        thread: chat(),
    });
    let lookup = stubbed.take("GET", "/threads/chat");
    let page = ThreadsPage {
        threads: vec![listed(|_| {})],
        runs: Vec::new(),
        next: None,
        newer: false,
    };
    assert_eq!(list_threads(&mut stubbed, page), [ThreadChange::Presence]);
    drop(lookup);
}

#[test]
fn a_question_asked_after_the_first_summary_failed_still_reaches_the_user() {
    let mut stubbed = working();
    stubbed.host_mut().observe_thread(Some(chat()));
    stubbed
        .take("GET", SUMMARY)
        .fail(StatusCode::SERVICE_UNAVAILABLE, "internal", "busy");
    stubbed.settle("the failure shows", |core, host| {
        core.host(host)
            .and_then(|data| data.thread_summary(&chat()))
            .is_some_and(|summary| summary.error.is_some())
    });
    let asked = stubbed.forge.publish(asking("question"));
    stubbed.take("GET", SUMMARY).respond(InspectorSummary {
        revision: asked,
        questions: vec![ThreadQuestionnaire {
            id: "question".into(),
            questions: Vec::new().into(),
        }],
        ..InspectorSummary::default()
    });
    stubbed.settle("the question shows", |core, host| {
        core.host(host)
            .and_then(|data| data.thread_summary(&chat()))
            .and_then(|summary| summary.value.as_ref())
            .is_some_and(|value| value.questions.len() == 1)
    });
    assert!(!problem(&stubbed));
}

#[test]
fn a_summary_request_that_fails_after_news_arrived_is_asked_again() {
    let mut stubbed = working();
    stubbed.host_mut().observe_thread(Some(chat()));
    let first = stubbed.take("GET", SUMMARY);
    stubbed.forge.publish(asking("question"));
    stubbed.apply_published();
    first.fail(StatusCode::SERVICE_UNAVAILABLE, "internal", "busy");
    let second = stubbed.take("GET", SUMMARY);
    assert!(
        !problem(&stubbed),
        "the user is not told about a failure the Editor is already repairing"
    );
    second.fail(StatusCode::SERVICE_UNAVAILABLE, "internal", "busy");
    stubbed.settle("the failure shows", |core, host| {
        core.host(host)
            .and_then(|data| data.thread_summary(&chat()))
            .is_some_and(|summary| summary.error.is_some())
    });
    stubbed.apply_published();
    assert!(
        !stubbed.forge.asked("GET", SUMMARY),
        "a failure without news waits for the user or the next event"
    );
}

#[test]
fn edits_an_older_forge_does_not_count_ask_it_once_when_the_turn_ends() {
    let mut stubbed = working();
    stubbed.host_mut().observe_thread(Some(chat()));
    stubbed
        .take("GET", SUMMARY)
        .respond(InspectorSummary::default());
    deliver(&mut stubbed, "the first summary", |event| {
        matches!(event, HostEvent::ThreadSummaryChanged { .. })
    });
    for index in 0..10 {
        stubbed.forge.publish(edited(&format!("edit-{index}")));
        stubbed.apply_published();
    }
    assert!(
        !stubbed.forge.asked("GET", SUMMARY),
        "an edit during the turn asks nothing"
    );
    let head = stubbed.forge.publish(Event::Run { run: finished(40) });
    let first = stubbed.take("GET", SUMMARY);
    stubbed.apply_published();
    assert!(
        !stubbed.forge.asked("GET", SUMMARY),
        "one request answers the whole turn"
    );
    first.respond(InspectorSummary {
        revision: head,
        ..InspectorSummary::default()
    });
    stubbed.settle("the summary covers the burst", |core, host| {
        core.host(host)
            .and_then(|data| data.thread_summary(&chat()))
            .and_then(|summary| summary.value.as_ref())
            .is_some_and(|value| value.revision == head)
    });
    stubbed.apply_published();
    assert!(!stubbed.forge.asked("GET", SUMMARY));
    stubbed.forge.publish(edited("edit-after-the-turn"));
    stubbed.take("GET", SUMMARY);
}

const fn counted(added: u64, removed: u64) -> ThreadEdits {
    ThreadEdits::Edited(EditTotals { added, removed })
}

fn settle_on_totals(stubbed: &mut StubbedHost, expected: &ThreadEdits) {
    let expected = expected.clone().totals();
    stubbed.settle("the edit totals", |core, host| {
        core.host(host)
            .and_then(|data| data.thread_summary(&chat()))
            .and_then(|summary| summary.value.as_ref())
            .is_some_and(|value| value.edits == expected)
    });
}

#[test]
fn counted_edits_survive_a_summary_and_a_reconnect_that_were_read_before_them() {
    let mut stubbed = working();
    stubbed.host_mut().observe_thread(Some(chat()));
    let first = stubbed.take("GET", SUMMARY);
    let known = stubbed
        .forge
        .publish_counted(edited("first"), counted(3, 1));
    stubbed.apply_published();
    first.respond(InspectorSummary::default());
    settle_on_totals(&mut stubbed, &counted(3, 1));

    stubbed.forge.close_streams();
    let again = stubbed.take("GET", SUMMARY);
    stubbed
        .forge
        .publish_counted(edited("second"), counted(9, 4));
    stubbed.apply_published();
    again.respond(InspectorSummary {
        revision: known,
        edits: counted(3, 1).totals(),
        ..InspectorSummary::default()
    });
    settle_on_totals(&mut stubbed, &counted(9, 4));
}

#[test]
fn counted_edits_never_ask_forge_for_the_summary_even_after_the_turn() {
    let mut stubbed = working();
    stubbed.host_mut().observe_thread(Some(chat()));
    stubbed
        .take("GET", SUMMARY)
        .respond(InspectorSummary::default());
    deliver(&mut stubbed, "the first summary", |event| {
        matches!(event, HostEvent::ThreadSummaryChanged { .. })
    });
    stubbed
        .forge
        .publish_counted(edited("during"), counted(3, 1));
    stubbed.forge.publish(Event::Run { run: finished(40) });
    stubbed
        .forge
        .publish_counted(edited("by-background-work"), counted(8, 2));
    settle_on_totals(&mut stubbed, &counted(8, 2));
    stubbed.apply_published();
    assert!(!stubbed.forge.asked("GET", SUMMARY));
}

#[test]
fn a_chat_points_at_its_agent_only_when_the_agent_needs_the_user() {
    let agent = ThreadId("agent".into());
    let state = |waiting: &[(&str, &str)]| State {
        threads: vec![
            listed(|_| {}),
            listed(|thread| {
                thread.id = agent.clone();
                thread.parent_thread_id = Some(chat());
                thread.spawned_by = Some("task".into());
            }),
        ],
        waiting: waiting
            .iter()
            .map(|(id, thread)| artisan_api::PendingItem {
                id: (*id).into(),
                thread_id: ThreadId((*thread).into()),
            })
            .collect(),
        ..empty_state()
    };
    let question = StubbedHost::start(state(&[("question", "agent")]), axum::Router::new());
    assert!(!question.host().is_waiting(&chat()));
    assert_eq!(question.host().pending_worker(&chat()), None);

    let approval = StubbedHost::start(
        state(&[("approval", "agent"), ("task", THREAD)]),
        axum::Router::new(),
    );
    assert!(approval.host().is_waiting(&chat()));
    assert_eq!(
        approval
            .host()
            .pending_worker(&chat())
            .map(|worker| &worker.id),
        Some(&agent)
    );
}
