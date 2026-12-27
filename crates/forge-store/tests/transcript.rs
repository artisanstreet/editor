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
async fn run_with(
    store: &Store,
    thread: &ThreadId,
    id: &RunId,
    status: RunStatus,
    continuation: Option<artisan_api::Continuation>,
) {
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
            continuation,
            seat: artisan_api::Seat::Primary,
        })
        .await
        .unwrap();
}

async fn run(store: &Store, thread: &ThreadId, id: &RunId, status: RunStatus) {
    run_with(store, thread, id, status, None).await;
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
async fn opening_at_live_work_starts_at_the_tail_and_earlier_pages_reach_collapsed_turns() {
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
    assert!(tail.more);
    assert_eq!(tail.items, stored[stored.len() - 40..]);
    assert_eq!(tail.work, <[artisan_api::WorkSpan; 0]>::default());
    assert_eq!(tail.runs.len(), 1);
    assert_eq!(tail.runs[0].id, live);
    assert!(serde_json::to_vec(&tail).unwrap().len() < 64 * 1024);

    let earlier = store
        .transcript_rows(
            &thread,
            ItemsQuery {
                before: Some(tail.items[0].position),
                after: None,
                limit: Some(120),
            },
        )
        .await
        .unwrap();
    assert!(!earlier.more);
    let rows: Vec<_> = earlier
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
    let finished: Vec<_> = earlier
        .work
        .iter()
        .filter(|span| span.run_id.as_ref() == Some(&done))
        .map(|span| (span.count, span.worked))
        .collect();
    assert_eq!(finished, [(300, true), (149, true)]);
    let live_items = earlier
        .items
        .iter()
        .filter(|item| item.run_id.as_ref() == Some(&live) && item.folds_into_work())
        .count();
    assert_eq!(live_items, 110);
    assert_eq!(earlier.items.last(), stored.get(stored.len() - 41));

    let span = earlier.work.iter().find(|span| span.count == 149).unwrap();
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
        let oldest = page
            .items
            .first()
            .map(|item| item.position)
            .into_iter()
            .chain(page.work.first().map(|span| span.first))
            .min();
        assert_eq!(page.items.len() + page.work.len(), 1);
        if !page.more {
            break;
        }
        assert!(oldest.is_some() && (before.is_none() || oldest < before));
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
    assert_eq!(reopened.runs.len(), 1);
    assert_eq!(reopened.runs[0].id, turn);

    let tail = store
        .transcript_items(
            &thread,
            Some(&agent.id),
            ItemsQuery {
                limit: Some(1),
                ..TAIL
            },
        )
        .await
        .unwrap();
    assert_eq!(tail.items, [second_step]);
    assert!(tail.more);
    let earlier = store
        .transcript_items(
            &thread,
            Some(&agent.id),
            ItemsQuery {
                before: Some(tail.items[0].position),
                ..TAIL
            },
        )
        .await
        .unwrap();
    assert_eq!(earlier.items, [first_step]);
    assert!(!earlier.more);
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
    serving.synchronize().await.unwrap();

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
    assert_eq!(shipped, steps[steps.len() - 49..]);
    assert!(page.more);
    assert_eq!(page.work, <[artisan_api::WorkSpan; 0]>::default());
    assert!(matches!(page.items[9].kind, ItemKind::UserMessage { .. }));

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
    let earlier = store
        .transcript_rows(
            &thread,
            ItemsQuery {
                before: Some(stopped.items[0].position),
                after: None,
                limit: Some(100),
            },
        )
        .await
        .unwrap();
    assert!(earlier.more);
    assert_eq!(
        earlier
            .items
            .iter()
            .map(|item| item.position)
            .collect::<Vec<_>>(),
        steps[341..441],
    );
}

#[tokio::test]
async fn paging_across_restarts_keeps_the_prompt_and_reply_together_and_the_work_reachable() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let stopped = RunId::from("stopped");
    run(&store, &thread, &stopped, RunStatus::Interrupted).await;
    let unfinished = put(&store, &thread, &stopped, Status::Done, shell("unfinished")).await;
    let initial = RunId::from("initial");
    run(&store, &thread, &initial, RunStatus::Interrupted).await;
    let prompt = put(
        &store,
        &thread,
        &initial,
        Status::Done,
        user("Compare", false),
    )
    .await;
    let mut commands = Vec::new();
    for _ in 0..12 {
        commands.push(put(&store, &thread, &initial, Status::Done, shell("measure")).await);
    }
    let retry = RunId::from("retry");
    let completed = RunId::from("completed");
    for (id, status) in [
        (&retry, RunStatus::Interrupted),
        (&completed, RunStatus::Done),
    ] {
        run_with(
            &store,
            &thread,
            id,
            status,
            Some(artisan_api::Continuation::Restart),
        )
        .await;
        put(&store, &thread, id, Status::Done, shell("check")).await;
    }
    let reply = put(
        &store,
        &thread,
        &completed,
        Status::Done,
        text("Done", Phase::Final),
    )
    .await;

    let earlier = store
        .transcript_rows(
            &thread,
            ItemsQuery {
                before: Some(commands.last().unwrap().position + 1),
                after: None,
                limit: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(earlier.items, std::slice::from_ref(&prompt));
    assert!(earlier.more);

    for after in [None, Some(0)] {
        let page = store
            .transcript_rows(
                &thread,
                ItemsQuery {
                    before: None,
                    after,
                    limit: Some(6),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            page.items,
            [unfinished.clone(), prompt.clone(), reply.clone()]
        );
        assert!(!page.more);
        assert_eq!(
            page.work.iter().map(|span| span.count).collect::<Vec<_>>(),
            [12, 1, 1]
        );
        let first = &page.work[0];
        let details = store
            .work_page(
                &thread,
                ItemsQuery {
                    after: Some(first.first - 1),
                    before: Some(first.last + 1),
                    limit: Some(20),
                },
            )
            .await
            .unwrap();
        assert_eq!(details.items, commands);
    }
}

#[tokio::test]
async fn compactions_stay_between_their_work_when_paging_in_either_direction() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let live = RunId::from("live");
    run(&store, &thread, &live, RunStatus::Running).await;
    let mut stored = Vec::new();
    for _ in 0..22 {
        let compact = ItemKind::Compaction {
            summary: None,
            tokens_before: None,
            tokens_after: None,
            switch: None,
        };
        stored.push(put(&store, &thread, &live, Status::Done, compact).await);
        for _ in 0..13 {
            stored.push(put(&store, &thread, &live, Status::Done, shell("check")).await);
        }
    }
    for forward in [false, true] {
        let mut cursor = 0;
        let mut expected = stored.as_slice();
        while !expected.is_empty() {
            let page = store
                .transcript_rows(
                    &thread,
                    ItemsQuery {
                        before: (!forward && cursor > 0).then_some(cursor),
                        after: forward.then_some(cursor),
                        limit: Some(40),
                    },
                )
                .await
                .unwrap();
            let count = expected.len().min(40);
            let (shown, rest) = if forward {
                expected.split_at(count)
            } else {
                let (rest, shown) = expected.split_at(expected.len() - count);
                (shown, rest)
            };
            assert_eq!(page.items, shown);
            assert_eq!(page.work, <[artisan_api::WorkSpan; 0]>::default());
            assert_eq!(page.more, !rest.is_empty());
            cursor = shown[if forward { count - 1 } else { 0 }].position;
            expected = rest;
        }
    }
}

#[tokio::test]
async fn pictures_an_agent_took_stay_in_one_piece_with_the_closed_work_around_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store).await;
    let done = RunId::from("done");
    run(&store, &thread, &done, RunStatus::Done).await;
    let mut work = Vec::new();
    for _ in 0..2 {
        work.push(put(&store, &thread, &done, Status::Done, shell("look")).await);
        let picture = ItemKind::Image {
            blob: artisan_api::BlobHash("window".into()),
            caption: None,
            source: artisan_api::ImageSource::Screen,
        };
        work.push(put(&store, &thread, &done, Status::Done, picture).await);
    }
    let reply = put(
        &store,
        &thread,
        &done,
        Status::Done,
        text("done", Phase::Final),
    )
    .await;
    let query = ItemsQuery {
        before: None,
        after: None,
        limit: Some(40),
    };
    let page = store.transcript_rows(&thread, query).await.unwrap();
    assert_eq!(page.items, [reply]);
    let [span] = page.work.as_slice() else {
        panic!("the work is split: {:?}", page.work);
    };
    assert_eq!(
        (span.first, span.last),
        (work[0].position, work[3].position)
    );
}
