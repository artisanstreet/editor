use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, Item, ItemId, ItemKind, ItemsQuery, Phase,
    ProjectId, Run, RunId, RunStatus, Status, ThreadId, ToolKind, Usage,
};
use forge_store::{NewItem, Store};

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn thread(store: &Store) -> ThreadId {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work".into(),
            name: None,
        })
        .await
        .unwrap();
    store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn put(
    store: &Store,
    thread: &ThreadId,
    run: &RunId,
    status: Status,
    kind: ItemKind,
) -> Item {
    store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: thread.clone(),
            run_id: Some(run.clone()),
            parent_id: None,
            native_id: None,
            status,
            kind,
        })
        .await
        .unwrap()
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn run(store: &Store, thread: &ThreadId, id: &RunId, status: RunStatus) {
    store
        .upsert_run(Run {
            config: None,
            id: id.clone(),
            thread_id: thread.clone(),
            engine: EngineId::Codex,
            model: None,
            input_cutoff: 0,
            state: artisan_api::RunOutcome::of(status).map_or(
                artisan_api::RunState::Running,
                |outcome| artisan_api::RunState::Finished {
                    outcome,
                    error: None,
                    ended_at: 0,
                },
            ),
            usage: Usage::default(),
            session_id: None,
            seq: 0,
            started_at: 0,
            continuation: None,
            seat: artisan_api::Seat::Primary,
        })
        .await
        .unwrap();
}

fn user(text: &str, steer: bool) -> ItemKind {
    ItemKind::UserMessage {
        text: text.into(),
        images: Vec::new(),
        steer,
        from_agent: None,
        sender: None,
    }
}

fn shell(command: &str) -> ItemKind {
    ItemKind::Tool {
        tool: ToolKind::Shell {
            command: command.into(),
            cwd: None,
            background: false,
            watch: false,
        },
        title: None,
        output: None,
        exit_code: Some(0),
        approval: None,
    }
}

fn text(text: &str, phase: Phase) -> ItemKind {
    ItemKind::AssistantMessage {
        text: text.into(),
        phase,
    }
}

async fn long_turns(store: &Store, thread: &ThreadId) -> (RunId, RunId, Vec<Item>) {
    let (done, live) = (RunId::from("done"), RunId::from("live"));
    run(store, thread, &done, RunStatus::Done).await;
    let mut stored = vec![
        put(
            store,
            thread,
            &done,
            Status::Done,
            user("Animate it", false),
        )
        .await,
    ];
    for step in 0..450 {
        let kind = match step {
            200 => user("Also the crawl", true),
            300 => ItemKind::Question {
                blocking: true,
                questions: artisan_api::Collection::Inline(Vec::new()),
                answers: None,
                answer_text: None,
            },
            step if step % 50 == 0 => text("Checking the rig.", Phase::Commentary),
            step => shell(&format!("cargo test -p anim{step}")),
        };
        let status = if step == 300 {
            Status::AwaitingUser
        } else {
            Status::Done
        };
        stored.push(put(store, thread, &done, status, kind).await);
    }
    stored.push(
        put(
            store,
            thread,
            &done,
            Status::Done,
            text("Animated.", Phase::Final),
        )
        .await,
    );
    run(store, thread, &live, RunStatus::Running).await;
    stored.push(
        put(
            store,
            thread,
            &live,
            Status::Done,
            user("Now the crawl", false),
        )
        .await,
    );
    for step in 0..150 {
        stored.push(
            put(
                store,
                thread,
                &live,
                Status::Done,
                shell(&format!("build {step}")),
            )
            .await,
        );
    }
    (done, live, stored)
}

#[tokio::test]
async fn a_long_turn_opens_as_its_rows_and_its_work_in_spans() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let (done, live, stored) = long_turns(&store, &thread).await;

    let tail = store
        .transcript_rows(
            &thread,
            ItemsQuery {
                before: None,
                after: None,
                limit: Some(40),
            },
        )
        .await
        .unwrap();
    assert!(!tail.more, "five rows fit one page");
    let rows: Vec<_> = tail
        .items
        .iter()
        .filter(|item| !item.folds_into_work())
        .map(|item| item.position)
        .collect();
    let expected: Vec<_> = stored
        .iter()
        .filter(|item| !item.folds_into_work())
        .map(|item| item.position)
        .collect();
    assert_eq!(rows, expected, "the messages, the question and the reply");
    let finished: Vec<_> = tail
        .work
        .iter()
        .filter(|span| span.run_id.as_ref() == Some(&done))
        .map(|span| (span.count, span.worked))
        .collect();
    assert_eq!(finished, [(300, true), (149, true)]);
    let live_items: Vec<_> = tail
        .items
        .iter()
        .filter(|item| item.run_id.as_ref() == Some(&live) && item.folds_into_work())
        .collect();
    assert_eq!(live_items.len(), 100);
    let rest = tail
        .work
        .iter()
        .find(|span| span.run_id.as_ref() == Some(&live))
        .expect("the live turn's older work");
    assert_eq!(rest.count, 50);
    assert!(rest.last < live_items[0].position);
    assert!(
        serde_json::to_vec(&tail).unwrap().len() < 64 * 1024,
        "opening reads a small page, not the turn"
    );

    let span = tail.work.iter().find(|span| span.count == 149).unwrap();
    let page = store
        .work_page(
            &thread,
            ItemsQuery {
                before: Some(span.last + 1),
                after: Some(span.first - 1),
                limit: Some(100),
            },
        )
        .await
        .unwrap();
    assert!(page.more);
    assert_eq!(page.items.len(), 100);
    assert_eq!(page.items.last().unwrap().position, span.last);
    assert!(page.items.iter().all(Item::folds_into_work));
}

#[tokio::test]
async fn row_pages_cover_the_thread_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let (.., stored) = long_turns(&store, &thread).await;
    let mut before = None;
    let (mut rows, mut counted, mut spans) = (0usize, 0u32, Vec::new());
    loop {
        let page = store
            .transcript_rows(
                &thread,
                ItemsQuery {
                    before,
                    after: None,
                    limit: Some(1),
                },
            )
            .await
            .unwrap();
        rows += page.items.len();
        counted += page.work.iter().map(|span| span.count).sum::<u32>();
        spans.extend(page.work.iter().map(|span| (span.first, span.last)));
        let oldest = page.items.first().map(|item| item.position);
        if !page.more {
            break;
        }
        before = oldest;
    }
    spans.sort_unstable();
    assert!(
        spans.windows(2).all(|pair| pair[0].1 < pair[1].0),
        "spans never overlap: {spans:?}"
    );
    assert_eq!(rows + counted as usize, stored.len());
}

const TAIL: ItemsQuery = ItemsQuery {
    before: None,
    after: None,
    limit: None,
};

#[tokio::test]
async fn a_reopened_thread_shows_what_changed_since_it_was_last_opened() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let thread = thread(&store).await;
    let turn = RunId::from("turn");
    run(&store, &thread, &turn, RunStatus::Running).await;
    let asked = put(&store, &thread, &turn, Status::Done, user("Rig it", false)).await;

    let first = store.transcript_rows(&thread, TAIL).await.unwrap();
    assert_eq!(
        first.items.iter().map(|item| &item.id).collect::<Vec<_>>(),
        [&asked.id],
        "the first open shows the message"
    );
    assert_eq!(
        first
            .runs
            .iter()
            .map(|run| (&run.id, run.status()))
            .collect::<Vec<_>>(),
        [(&turn, RunStatus::Running)],
        "the first open shows the turn working"
    );

    let answered = put(
        &store,
        &thread,
        &turn,
        Status::Done,
        text("Rigged.", Phase::Final),
    )
    .await;
    run(&store, &thread, &turn, RunStatus::Done).await;

    let reopened = store.transcript_rows(&thread, TAIL).await.unwrap();
    assert_eq!(
        reopened
            .items
            .iter()
            .map(|item| &item.id)
            .collect::<Vec<_>>(),
        [&asked.id, &answered.id],
        "the reopened thread shows the reply written after the first open"
    );
    assert_eq!(
        reopened
            .runs
            .iter()
            .map(|run| (&run.id, run.status()))
            .collect::<Vec<_>>(),
        [(&turn, RunStatus::Done)],
        "the reopened thread shows the turn finished"
    );
    assert_eq!(
        store.transcript_rows(&thread, TAIL).await.unwrap(),
        reopened,
        "opening again without changes shows the same page"
    );
}

#[tokio::test]
async fn a_reopened_agent_shows_the_work_it_did_since() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let thread = thread(&store).await;
    let turn = RunId::from("turn");
    run(&store, &thread, &turn, RunStatus::Running).await;
    let agent = put(
        &store,
        &thread,
        &turn,
        Status::Running,
        text("Delegating.", Phase::Commentary),
    )
    .await;
    let child = |kind| NewItem {
        id: ItemId::new(),
        thread_id: thread.clone(),
        run_id: Some(turn.clone()),
        parent_id: Some(agent.id.clone()),
        native_id: None,
        status: Status::Done,
        kind,
    };
    let first_step = store.upsert_item(child(shell("ls"))).await.unwrap();
    let opened = store
        .transcript_page(&thread, Some(&agent.id), TAIL)
        .await
        .unwrap();
    assert_eq!(
        opened.items.iter().map(|item| &item.id).collect::<Vec<_>>(),
        [&first_step.id],
        "the agent opens on its first step"
    );

    let second_step = store
        .upsert_item(child(shell("cargo check")))
        .await
        .unwrap();
    let reopened = store
        .transcript_page(&thread, Some(&agent.id), TAIL)
        .await
        .unwrap();
    assert_eq!(
        reopened
            .items
            .iter()
            .map(|item| &item.id)
            .collect::<Vec<_>>(),
        [&first_step.id, &second_step.id],
        "the reopened agent shows the step it took after the first open"
    );
}

#[tokio::test]
async fn a_thread_reopened_through_another_forge_generation_shows_its_writes() {
    let directory = tempfile::tempdir().unwrap();
    let serving = Store::open(directory.path()).unwrap();
    let thread = thread(&serving).await;
    let turn = RunId::from("turn");
    run(&serving, &thread, &turn, RunStatus::Running).await;
    let asked = put(
        &serving,
        &thread,
        &turn,
        Status::Done,
        user("Rig it", false),
    )
    .await;
    let mut cursor = serving.head();
    serving.transcript_rows(&thread, TAIL).await.unwrap();

    let working = Store::join(directory.path()).unwrap();
    let answered = put(
        &working,
        &thread,
        &turn,
        Status::Done,
        text("Rigged.", Phase::Final),
    )
    .await;
    serving.synchronize(&mut cursor).await.unwrap();

    let reopened = serving.transcript_rows(&thread, TAIL).await.unwrap();
    assert_eq!(
        reopened
            .items
            .iter()
            .map(|item| &item.id)
            .collect::<Vec<_>>(),
        [&asked.id, &answered.id],
        "the serving Forge shows the reply another generation wrote"
    );
}

#[tokio::test]
async fn live_work_split_by_prompts_spends_one_page_on_the_newest_steps() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let live = RunId::from("live");
    run(&store, &thread, &live, RunStatus::Running).await;
    let mut steps = Vec::new();
    for (span, size) in [150, 150, 150, 40].into_iter().enumerate() {
        put(
            &store,
            &thread,
            &live,
            Status::Done,
            user(&format!("prompt {span}"), false),
        )
        .await;
        for call in 0..size {
            let item = put(
                &store,
                &thread,
                &live,
                Status::Done,
                shell(&format!("step {span}.{call}")),
            )
            .await;
            steps.push(item.position);
        }
    }
    let page = store
        .transcript_rows(
            &thread,
            ItemsQuery {
                before: None,
                after: None,
                limit: Some(50),
            },
        )
        .await
        .unwrap();
    let shipped: Vec<_> = page
        .items
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::Tool { .. }))
        .map(|item| item.position)
        .collect();
    let folded: u32 = page.work.iter().map(|span| span.count).sum();
    assert_eq!(shipped, steps[steps.len() - 100..]);
    assert_eq!(shipped.len() + folded as usize, steps.len());
    assert!(page.work.iter().all(|span| span.last < shipped[0]));

    run(&store, &thread, &live, RunStatus::Interrupted).await;
    let stopped = store
        .transcript_rows(
            &thread,
            ItemsQuery {
                before: None,
                after: None,
                limit: Some(50),
            },
        )
        .await
        .unwrap();
    assert_eq!(stopped.items, page.items);
    assert_eq!(stopped.work, page.work);
    let boundary = stopped.work.last().unwrap();
    let earlier = store
        .work_page(
            &thread,
            ItemsQuery {
                before: Some(boundary.last + 1),
                after: Some(boundary.first - 1),
                limit: Some(100),
            },
        )
        .await
        .unwrap();
    assert!(!earlier.more);
    assert_eq!(
        earlier
            .items
            .iter()
            .map(|item| item.position)
            .collect::<Vec<_>>(),
        steps[300..390],
    );
}
