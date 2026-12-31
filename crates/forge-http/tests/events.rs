use crate::events::Cursor;
use crate::tests::{forge, paired, read_events};
use artisan_api::{
    EditTotals, Envelope, Event, ItemId, LiveCoverage, LiveTarget, ThreadEdits, ThreadId,
};

fn live(text: &str, append: bool, total: u64, revision: u64) -> Envelope {
    Envelope {
        seq: None,
        live_revision: revision,
        edits: None,
        event: Event::Live {
            thread_id: ThreadId::from("thread"),
            target: LiveTarget::Text {
                item_id: ItemId::from("reply"),
            },
            text: text.into(),
            append,
            coverage: LiveCoverage { start: 0, total },
        },
    }
}

fn render(snapshot: &[Event], queued: &[Envelope], cursor: &mut Cursor) -> String {
    let mut rendered = String::new();
    let snapshot = snapshot.iter().cloned().map(|event| Envelope {
        seq: None,
        live_revision: u64::MAX,
        edits: None,
        event,
    });
    let delivered = queued
        .iter()
        .filter(|envelope| cursor.accept(envelope))
        .cloned();
    for envelope in snapshot.chain(delivered.collect::<Vec<_>>()) {
        if let Event::Live { text, append, .. } = envelope.event {
            if !append {
                rendered.clear();
            }
            rendered.push_str(&text);
        }
    }
    rendered
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_ahead_of_the_forge_database_is_told_to_reset() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "laptop").await;
    let ahead = store.head() + 1_000;
    let response = editor
        .http()
        .get(editor.url(&format!("/events?since={ahead}")))
        .send()
        .await
        .unwrap();
    let events = read_events(
        response,
        "the reset for a cursor from a newer database",
        |envelope| envelope.event == Event::Reset,
    )
    .await;
    assert!(matches!(events[0].event, Event::Hello { .. }));
    assert_eq!(events.len(), 2, "nothing is sent between Hello and Reset");
}

#[test]
fn a_reset_published_before_the_live_snapshot_still_reaches_the_client() {
    let mut cursor = Cursor::after_snapshot(10, 5, &[]);
    let reset = Envelope {
        seq: None,
        live_revision: 3,
        edits: None,
        event: Event::Reset,
    };
    assert!(
        cursor.accept(&reset),
        "a reset stands for durable changes the snapshot never carries"
    );
}

#[test]
fn a_relayed_delta_already_in_a_peer_snapshot_is_not_appended_twice() {
    let snapshot = [live("hello world", false, 11, 0).event];
    let mut cursor = Cursor::after_snapshot(0, 5, &snapshot);
    let queued = [
        live("hello", false, 5, 6),
        live(" world", true, 11, 7),
        live("!", true, 12, 8),
    ];
    assert_eq!(render(&snapshot, &queued, &mut cursor), "hello world!");
}

#[test]
fn a_relayed_append_covered_by_the_snapshot_is_dropped() {
    let snapshot = [live("hello world", false, 11, 0).event];
    let mut cursor = Cursor::after_snapshot(0, 5, &snapshot);
    let queued = [live(" world", true, 11, 6), live("!", true, 12, 7)];
    assert_eq!(render(&snapshot, &queued, &mut cursor), "hello world!");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_editors_that_ask_for_browsers_are_sent_them() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "laptop").await;
    let last_engine = *artisan_api::EngineId::ALL
        .last()
        .expect("invariant: Forge knows at least one engine");
    let is_last_engine = |envelope: &Envelope| matches!(&envelope.event, Event::Engine { status, .. } if status.engine == last_engine);
    let released = editor
        .http()
        .get(editor.url("/events?since=0"))
        .send()
        .await
        .unwrap();
    let sentinel = |envelope: &Envelope| matches!(&envelope.event, Event::Setting { key, .. } if key == "after_browsers");
    let publish_after_hello = |envelope: &Envelope| {
        if matches!(envelope.event, Event::Hello { .. }) {
            store.publish_live(Event::Browsers {
                browsers: artisan_api::Browsers::Starting {
                    address: "127.0.0.1:1".to_owned(),
                },
                revision: None,
            });
            store.publish_live(Event::Setting {
                key: "after_browsers".to_owned(),
                value: serde_json::Value::Null,
            });
        }
        sentinel(envelope)
    };
    let released = read_events(
        released,
        "the event after the browsers",
        publish_after_hello,
    )
    .await;
    assert!(
        released.iter().any(is_last_engine),
        "the released Editor read the whole stream"
    );
    assert!(
        !released
            .iter()
            .any(|envelope| matches!(envelope.event, Event::Browsers { .. })),
        "an Editor released before browsers existed can't read them"
    );

    let current = editor
        .http()
        .get(editor.url("/events?since=0&browsers=true"))
        .send()
        .await
        .unwrap();
    read_events(current, "the browsers", |envelope| {
        matches!(envelope.event, Event::Browsers { .. })
    })
    .await;
}

fn engine_changes(
    revision: Option<u64>,
    sign_in: artisan_api::SignInState,
    usage: Option<artisan_api::UsageLimits>,
    discovery: artisan_api::DiscoveryState,
) -> [Event; 3] {
    let engine = artisan_api::EngineId::Claude;
    [
        Event::EngineSignIn {
            engine,
            sign_in,
            revision,
        },
        Event::EngineUsage {
            engine,
            usage,
            revision,
        },
        Event::EngineDiscovery {
            engine,
            discovery,
            revision,
        },
    ]
}

fn publish_engine_changes(store: &forge_store::Store, rev: u64) {
    for event in engine_changes(
        Some(rev),
        artisan_api::SignInState::SignedOut,
        None,
        artisan_api::DiscoveryState::Refreshing {
            last_success_at: None,
        },
    ) {
        store.publish_live(event);
    }
    store.publish_live(Event::Setting {
        key: "after_delta".to_owned(),
        value: serde_json::Value::Null,
    });
}

fn check_engine_deltas(received: &[Envelope], engines: Vec<artisan_api::EngineStatus>) {
    let current = engines
        .into_iter()
        .find(|status| status.engine == artisan_api::EngineId::Claude)
        .expect("Claude is present in the HTTP snapshot");
    let deltas = received
        .iter()
        .map(|e| &e.event)
        .filter(|event| {
            matches!(
                event,
                Event::EngineSignIn { .. }
                    | Event::EngineUsage { .. }
                    | Event::EngineDiscovery { .. }
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        deltas,
        engine_changes(None, current.sign_in, current.usage, current.discovery).each_ref(),
        "deltas must read current state without acknowledging another queued change"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn current_revisions_skip_initial_engine_and_browser_bursts_and_deltas_gate_granular_events()
{
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "delta-client").await;
    let warmup = editor
        .http()
        .get(editor.url("/events?since=0&browsers=true&deltas=true"))
        .send()
        .await
        .unwrap();
    let initial = read_events(warmup, "browser listener settled", |envelope| {
        matches!(
            &envelope.event,
            Event::Browsers { browsers, .. }
                if !matches!(browsers, artisan_api::Browsers::Starting { .. })
        )
    })
    .await;
    let checkpoints: Vec<_> = initial
        .iter()
        .filter_map(|envelope| {
            if let Event::Engine { revision, .. } = envelope.event {
                Some(revision)
            } else {
                None
            }
        })
        .collect();
    let (complete, interrupted) = checkpoints.split_last().expect("full engine snapshot");
    assert_eq!(checkpoints.len(), artisan_api::EngineId::ALL.len());
    assert!(interrupted.iter().all(Option::is_none));
    assert!(complete.is_some());
    let state: artisan_api::State = editor
        .http()
        .get(editor.url("/state?compact=true"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let engines_rev = state.engines_revision.expect("engines_revision");
    let browsers_rev = state.browsers_revision.expect("browsers_revision");
    let sentinel = |envelope: &Envelope| matches!(&envelope.event, Event::Setting { key, .. } if key == "after_delta");

    let delta_url = format!(
        "/events?since={}&summary=true&browsers=true&deltas=true&engines_since={engines_rev}&browsers_since={browsers_rev}",
        state.head
    );
    let stream = editor
        .http()
        .get(editor.url(&delta_url))
        .send()
        .await
        .unwrap();
    let received = read_events(stream, "delta events", |envelope| {
        if matches!(envelope.event, Event::Hello { .. }) {
            publish_engine_changes(&store, engines_rev + 1);
        }
        sentinel(envelope)
    })
    .await;
    assert!(
        !received
            .iter()
            .any(|e| matches!(e.event, Event::Engine { .. } | Event::Browsers { .. }))
    );
    check_engine_deltas(&received, state.engines);

    let legacy = editor
        .http()
        .get(editor.url(&format!("/events?since={}", state.head)))
        .send()
        .await
        .unwrap();
    let legacy_events = read_events(legacy, "legacy translated engine event", |envelope| {
        if matches!(envelope.event, Event::Hello { .. }) {
            publish_engine_changes(&store, engines_rev + 2);
        }
        sentinel(envelope)
    })
    .await;
    assert!(!legacy_events.iter().any(|e| matches!(
        e.event,
        Event::EngineDiscovery { .. } | Event::EngineUsage { .. } | Event::EngineSignIn { .. }
    )));
}

#[derive(Clone)]
struct DeltaIds {
    observed: ThreadId,
    background: ThreadId,
    obs_run: artisan_api::RunId,
    bg_run: artisan_api::RunId,
    noop_item: ItemId,
    wait_item: ItemId,
}

#[tokio::test(flavor = "multi_thread")]
async fn delta_stream_emits_run_usage_for_observed_and_drops_background_usage_and_noop_items() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "delta-filter").await;
    let ids = seed_delta_threads(&store).await;
    let head = store.head();
    let url = format!(
        "/events?since={head}&summary=true&thread={}&deltas=true",
        ids.observed
    );
    let stream = editor.http().get(editor.url(&url)).send().await.unwrap();
    let trigger = store.clone();
    let task_ids = ids.clone();
    let received = read_events(stream, "filtered delta stream", move |envelope| {
        if matches!(envelope.event, Event::Hello { .. }) {
            trigger.publish_live(Event::Setting {
                key: "delta_ready".to_owned(),
                value: serde_json::Value::Bool(true),
            });
        }
        if matches!(&envelope.event, Event::Setting { key, .. } if key == "delta_ready") {
            let s = trigger.clone();
            let ids = task_ids.clone();
            tokio::spawn(async move { publish_delta_workload(&s, &ids).await });
        }
        matches!(&envelope.event, Event::Setting { key, .. } if key == "delta_done")
    })
    .await;

    let obs_runs: Vec<_> = received
        .iter()
        .filter(|e| matches!(&e.event, Event::Run { run } if run.id == ids.obs_run))
        .collect();
    assert_eq!(obs_runs.len(), 1);
    assert!(
        matches!(&obs_runs[0].event, Event::Run { run } if run.session_id.is_none() && run.config.is_none())
    );
    assert!(received.iter().any(|e| matches!(
        &e.event,
        Event::RunUsage { id, usage, .. } if *id == ids.obs_run && usage.input == 100
    )));
    let bg_runs = received
        .iter()
        .filter(|e| matches!(&e.event, Event::Run { run } if run.id == ids.bg_run))
        .count();
    assert_eq!(bg_runs, 2);
    assert!(
        !received
            .iter()
            .any(|e| matches!(&e.event, Event::RunUsage { id, .. } if *id == ids.bg_run))
    );
    assert!(
        !received
            .iter()
            .any(|e| matches!(&e.event, Event::ItemState { id, .. } if *id == ids.noop_item))
    );
    let wait_states: Vec<_> = received
        .iter()
        .filter_map(|e| {
            if let Event::ItemState { id, status, .. } = &e.event
                && *id == ids.wait_item
            {
                Some(*status)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        wait_states,
        vec![artisan_api::Status::AwaitingUser, artisan_api::Status::Done]
    );
}

async fn seed_delta_threads(store: &forge_store::Store) -> DeltaIds {
    let project = store
        .create_project(artisan_api::CreateProject {
            id: artisan_api::ProjectId::new(),
            path: "/delta-filter".into(),
            name: None,
        })
        .await
        .unwrap();
    let new_thread = || artisan_api::CreateThread {
        id: ThreadId::new(),
        project_id: project.id.clone(),
        title: None,
        config: artisan_api::EngineConfig::new(artisan_api::EngineId::Claude),
        parent_thread_id: None,
        spawned_by: None,
    };
    let observed = store.create_thread(new_thread()).await.unwrap().id;
    let background = store.create_thread(new_thread()).await.unwrap().id;
    DeltaIds {
        observed,
        background,
        obs_run: artisan_api::RunId::new(),
        bg_run: artisan_api::RunId::new(),
        noop_item: ItemId::new(),
        wait_item: ItemId::new(),
    }
}

async fn publish_delta_workload(store: &forge_store::Store, ids: &DeltaIds) {
    let make_run =
        |id: &artisan_api::RunId, thread_id: &ThreadId, input: u64, state| artisan_api::Run {
            config: Some(artisan_api::EngineConfig::new(
                artisan_api::EngineId::Claude,
            )),
            id: id.clone(),
            thread_id: thread_id.clone(),
            engine: artisan_api::EngineId::Claude,
            model: Some("claude-sonnet-4-6".into()),
            input_cutoff: 0,
            state,
            usage: artisan_api::Usage {
                input,
                ..artisan_api::Usage::default()
            },
            session_id: Some("sess_secret".into()),
            seq: 0,
            started_at: 1,
            continuation: None,
            seat: artisan_api::Seat::Primary,
        };
    let done = artisan_api::RunState::Finished {
        outcome: artisan_api::RunOutcome::Done,
        error: None,
        ended_at: 2,
    };
    for (run_id, thread, input, state) in [
        (
            &ids.obs_run,
            &ids.observed,
            10,
            artisan_api::RunState::Running,
        ),
        (
            &ids.obs_run,
            &ids.observed,
            100,
            artisan_api::RunState::Running,
        ),
        (
            &ids.bg_run,
            &ids.background,
            10,
            artisan_api::RunState::Running,
        ),
        (
            &ids.bg_run,
            &ids.background,
            200,
            artisan_api::RunState::Running,
        ),
        (&ids.bg_run, &ids.background, 300, done),
    ] {
        store
            .upsert_run(make_run(run_id, thread, input, state))
            .await
            .unwrap();
    }
    for (id, statuses, kind) in [
        (
            &ids.noop_item,
            [artisan_api::Status::Running, artisan_api::Status::Done],
            artisan_api::ItemKind::AssistantMessage {
                text: "hi".into(),
                phase: artisan_api::Phase::Final,
            },
        ),
        (
            &ids.wait_item,
            [artisan_api::Status::AwaitingUser, artisan_api::Status::Done],
            artisan_api::ItemKind::Question {
                blocking: true,
                questions: artisan_api::Collection::Inline(Vec::new()),
                answers: None,
                answer_text: None,
            },
        ),
    ] {
        for status in statuses {
            store
                .upsert_item(forge_store::NewItem {
                    id: id.clone(),
                    thread_id: ids.background.clone(),
                    run_id: None,
                    parent_id: None,
                    native_id: None,
                    status,
                    kind: kind.clone(),
                })
                .await
                .unwrap();
        }
    }
    store.publish_live(Event::Setting {
        key: "delta_done".to_owned(),
        value: serde_json::Value::Bool(true),
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn settling_a_thread_updates_the_settled_count_of_editors_that_ask_for_it() {
    use artisan_api::{CreateProject, CreateThread, EngineConfig, EngineId, ProjectId};

    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "laptop").await;
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work".to_owned(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let response = editor
        .http()
        .get(editor.url(&format!("/events?since={}&settled=true", store.head())))
        .send()
        .await
        .unwrap();
    let settle = |envelope: &Envelope| {
        if envelope.event == (Event::SettledThreads { count: 0 }) {
            let (store, id) = (store.clone(), thread.id.clone());
            tokio::spawn(async move { store.settle_thread(&id, store.head()).await.unwrap() });
        }
        envelope.event == (Event::SettledThreads { count: 1 })
    };
    let events = read_events(response, "the count after settling", settle).await;
    let counts: Vec<_> = events
        .iter()
        .filter(|envelope| matches!(envelope.event, Event::SettledThreads { .. }))
        .map(|envelope| envelope.event.clone())
        .collect();
    assert_eq!(
        counts,
        [
            Event::SettledThreads { count: 0 },
            Event::SettledThreads { count: 1 }
        ]
    );
}

fn edit(
    id: &ItemId,
    thread: &ThreadId,
    status: artisan_api::Status,
    diff: &str,
) -> forge_store::NewItem {
    forge_store::NewItem {
        id: id.clone(),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status,
        kind: artisan_api::ItemKind::Tool {
            tool: artisan_api::ToolKind::Edit {
                changes: vec![artisan_api::FileChange {
                    path: "garden.rs".into(),
                    op: artisan_api::FileOp::Modify,
                    diff: Some(diff.into()),
                }]
                .into(),
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        },
    }
}

fn edits_sent(events: Vec<Envelope>) -> Vec<ThreadEdits> {
    events
        .into_iter()
        .filter_map(|envelope| envelope.edits)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_edit_of_the_open_thread_carries_what_its_edits_add_up_to() {
    use artisan_api::Status::{Done, Running};
    const ONE: &str = "@@ -1 +1,2 @@\n-old\n+new\n+more\n";
    const TWO: &str = "@@ -1,2 +1 @@\n-old\n-older\n+new\n";
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "laptop").await;
    let ids = seed_delta_threads(&store).await;
    let since = store.head();
    let path = editor.url(&format!(
        "/events?since={since}&summary=true&deltas=true&thread={}",
        ids.observed
    ));
    let open = || async { editor.http().get(&path).send().await.unwrap() };
    let (first, second) = (ItemId::from("first"), ItemId::from("second"));
    store
        .upsert_item(edit(&ItemId::from("elsewhere"), &ids.background, Done, ONE))
        .await
        .unwrap();
    let replaced = |id: &ItemId| forge_store::NewItem {
        kind: artisan_api::ItemKind::Tool {
            tool: artisan_api::ToolKind::Shell {
                command: "cat garden.rs".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        },
        ..edit(id, &ids.observed, Done, ONE)
    };
    let changes = std::sync::Mutex::new(
        [
            edit(&first, &ids.observed, Running, ONE),
            edit(&first, &ids.observed, Done, ONE),
            edit(&second, &ids.observed, Done, TWO),
            edit(&second, &ids.observed, Done, ONE),
            replaced(&second),
            replaced(&first),
        ]
        .into_iter(),
    );
    let received = read_events(open().await, "the last edit", |envelope| {
        if !matches!(envelope.event, Event::Hello { .. } | Event::Item { .. }) {
            return false;
        }
        let next = changes.lock().unwrap().next();
        let done = next.is_none();
        if let Some(change) = next {
            let store = store.clone();
            tokio::spawn(async move { store.upsert_item(change).await.unwrap() });
        }
        done
    })
    .await;
    let edited = |added, removed| ThreadEdits::Edited(EditTotals { added, removed });
    assert_eq!(
        edits_sent(received),
        [
            ThreadEdits::Unedited,
            edited(2, 1),
            edited(3, 3),
            edited(4, 2),
            edited(2, 1),
            ThreadEdits::Unedited,
        ],
        "another thread's edit sends no totals"
    );

    let last = store
        .upsert_item(edit(&second, &ids.observed, Done, TWO))
        .await
        .unwrap()
        .seq;
    let received = read_events(open().await, "the replayed edit", |envelope| {
        envelope.seq == Some(last)
    })
    .await;
    assert_eq!(edits_sent(received).last(), Some(&edited(1, 2)));
}

async fn observe_settled_count(streams: &mut [tokio::sync::mpsc::Receiver<u32>], expected: u32) {
    for (index, stream) in streams.iter_mut().enumerate() {
        let count = test_support::wait::within(
            &format!("settled count {expected} on stream {index}"),
            std::time::Duration::from_secs(10),
            stream.recv(),
        )
        .await;
        assert_eq!(count, Some(expected), "stream {index}");
    }
}

async fn drive_settled_transitions(
    store: forge_store::Store,
    t1: ThreadId,
    t2: ThreadId,
    counts: &mut [tokio::sync::mpsc::Receiver<u32>],
) {
    use artisan_api::UpdateThread;
    use std::collections::HashSet;

    observe_settled_count(counts, 0).await;
    store.settle_thread(&t1, store.head()).await.unwrap();
    observe_settled_count(counts, 1).await;
    store
        .insert_user_message(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: t1.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: artisan_api::Status::Done,
            kind: artisan_api::ItemKind::UserMessage {
                text: "activity bump".into(),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: None,
            },
        })
        .await
        .unwrap();
    observe_settled_count(counts, 0).await;
    store.settle_thread(&t1, store.head()).await.unwrap();
    observe_settled_count(counts, 1).await;
    store
        .update_thread(
            &t1,
            UpdateThread {
                archived: Some(true),
                ..UpdateThread::default()
            },
        )
        .await
        .unwrap();
    observe_settled_count(counts, 0).await;
    store.settle_thread(&t2, store.head()).await.unwrap();
    observe_settled_count(counts, 1).await;
    store
        .remove_inactive_threads(i64::MAX, HashSet::new(), 100)
        .await
        .unwrap();
    observe_settled_count(counts, 0).await;
    store.publish_live(Event::Setting {
        key: "settled_done".to_owned(),
        value: serde_json::Value::Bool(true),
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn multiple_settled_streams_track_settle_unread_archive_and_removal() {
    use artisan_api::{CreateProject, CreateThread, EngineConfig, EngineId, ProjectId};

    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "laptop").await;
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work".to_owned(),
            name: None,
        })
        .await
        .unwrap();
    let thread1 = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id.clone(),
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let thread2 = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();

    let url = editor.url(&format!("/events?since={}&settled=true", store.head()));
    let mut streams = Vec::new();
    for _ in 0..4 {
        let response = editor.http().get(&url).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        streams.push(response);
    }

    let mut counts = Vec::new();
    let mut handles = Vec::new();
    for response in streams {
        let (report, count) = tokio::sync::mpsc::channel(1);
        counts.push(count);
        handles.push(tokio::spawn(async move {
            let events = read_events(response, "settled transitions", |envelope| {
                if let Event::SettledThreads { count } = &envelope.event {
                    report.try_send(*count).unwrap();
                }
                matches!(
                    &envelope.event,
                    Event::Setting { key, .. } if key == "settled_done"
                )
            })
            .await;
            events
                .into_iter()
                .filter_map(|envelope| {
                    if let Event::SettledThreads { count } = envelope.event {
                        Some(count)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        }));
    }

    drive_settled_transitions(store, thread1.id, thread2.id, &mut counts).await;
    for handle in handles {
        assert_eq!(handle.await.unwrap(), [0, 1, 0, 1, 0, 1, 0]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_computers_receive_counts_without_a_backlog_or_conversation_content() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "idle").await;
    let ids = seed_delta_threads(&store).await;
    let response = editor
        .http()
        .get(editor.url("/events?since=0&view=activity&browsers=true&settled=true"))
        .send()
        .await
        .unwrap();
    let received = read_events(response, "activity after a run starts", move |envelope| {
        if let Event::Activity { activity } = &envelope.event {
            if activity.running == 1 {
                return true;
            }
            let store = store.clone();
            let ids = ids.clone();
            tokio::spawn(async move {
                publish_delta_workload(&store, &ids).await;
            });
        }
        false
    })
    .await;
    assert!(matches!(received[0].event, Event::Hello { .. }));
    assert_eq!(received.len(), 3, "{received:?}");
    assert!(matches!(received[1].event, Event::Activity { activity } if activity.running == 0));
    assert!(matches!(received[2].event, Event::Activity { activity } if activity.running == 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn sidebar_has_projects_and_summaries_and_cannot_request_transcript_or_engine_events() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "sidebar").await;
    let ids = seed_delta_threads(&store).await;
    let state: artisan_api::State = editor
        .http()
        .get(editor.url("/state?view=sidebar"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(state.threads.iter().any(|thread| thread.id == ids.observed));
    assert!(!state.projects.is_empty());
    assert!(state.engines.is_empty() && state.settings.is_empty() && state.browsers.is_none());
    publish_delta_workload(&store, &ids).await;
    let response = editor
        .http()
        .get(editor.url(&format!(
            "/events?since={}&view=sidebar&thread={}&browsers=true&settled=true",
            state.head, ids.background
        )))
        .send()
        .await
        .unwrap();
    let received = read_events(response, "sidebar after answering a question", |envelope| {
        matches!(&envelope.event, Event::ItemState { id, status: artisan_api::Status::Done, .. } if id == &ids.wait_item)
    }).await;
    assert!(received.iter().all(|env| matches!(
        env.event,
        Event::Hello { .. } | Event::Run { .. } | Event::ItemState { .. } | Event::Thread { .. }
    )));
    assert!(
        received
            .iter()
            .any(|env| matches!(&env.event, Event::Run { run } if run.id == ids.obs_run))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_head_never_hides_a_requested_range_of_transcript_rows() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "page").await;
    let ids = seed_delta_threads(&store).await;
    let before = store.head();
    publish_delta_workload(&store, &ids).await;
    let current = store.head();
    for params in [
        format!("resume={before}&rows=chains"),
        format!("resume={current}&rows=items&after=0"),
    ] {
        let page: artisan_api::RowsPage = editor
            .http()
            .get(editor.url(&format!(
                "/threads/{}/transcript?compact=true&{params}",
                ids.background
            )))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(page.rows.iter().any(
            |row| matches!(row, artisan_api::PageRow::Item(item) if item.id == ids.noop_item)
        ));
        assert!(
            page.runs
                .iter()
                .all(|run| run.config.is_none() && run.session_id.is_none())
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_conversation_is_validated_without_sending_the_transcript_twice() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "resume").await;
    let ids = seed_delta_threads(&store).await;
    let head = store.state_compact().await.unwrap().head;
    let url = editor.url(&format!(
        "/threads/{}/transcript?compact=true&resume={head}",
        ids.background
    ));
    let unchanged: Option<artisan_api::ItemsPage> = editor
        .http()
        .get(&url)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(unchanged.is_none());
    publish_delta_workload(&store, &ids).await;
    let updated: artisan_api::ItemsPage = editor
        .http()
        .get(&url)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(updated.items.iter().any(|item| item.id == ids.noop_item));
    let metadata: serde_json::Value = editor
        .http()
        .get(editor.url(&format!("/state?compact=true&resume={head}")))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(metadata["resumed_from"], head);
    let state: artisan_api::State = serde_json::from_value(metadata).unwrap();
    assert!(state.threads.is_empty() && state.projects.is_empty());
    assert!(state.head > head);
    let response = editor
        .http()
        .get(editor.url(&format!(
            "/events?since={head}&summary=true&thread={}",
            ids.background
        )))
        .send()
        .await
        .unwrap();
    let events = read_events(
        response,
        "backlog for the saved conversation",
        |event| matches!(&event.event, Event::Item { item } if item.id == ids.wait_item),
    )
    .await;
    assert!(
        events
            .iter()
            .any(|event| matches!(&event.event, Event::Item { item } if item.id == ids.noop_item))
    );
    let invalid = state.head + 100;
    let response = editor
        .http()
        .get(editor.url(&format!("/events?since={invalid}&view=sidebar")))
        .send()
        .await
        .unwrap();
    let events = read_events(response, "a sidebar reset after rollback", |event| {
        matches!(event.event, Event::Reset)
    })
    .await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event.event, Event::Reset))
    );
}
