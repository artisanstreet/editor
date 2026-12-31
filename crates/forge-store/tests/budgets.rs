use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, ItemsQuery, ProjectId,
    Run, RunId, RunOutcome, Status, ThreadId, ThreadsQuery, ToolKind,
};
use forge_store::{NewItem, Store};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use test_support::items::{assistant_reply as reply, successful_shell, user_message as prompt};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    limit: u64,
    reason: String,
}

fn budget(name: &str) -> Budget {
    let mut budgets: BTreeMap<String, Budget> =
        serde_json::from_str(include_str!("budgets/store.json"))
            .expect("the budget file is valid JSON");
    budgets
        .remove(name)
        .unwrap_or_else(|| panic!("budgets/store.json has no {name}"))
}

struct Counted {
    _directory: tempfile::TempDir,
    _lock: forge_store::DataLock,
    store: Store,
    steps: Arc<AtomicU64>,
}

impl Counted {
    fn open() -> Self {
        let directory = tempfile::tempdir().expect("a Forge data folder");
        let steps = Arc::new(AtomicU64::new(0));
        let counting = Arc::clone(&steps);
        let connections = forge_store::Connections::new(move |path| {
            let mut conn = rusqlite::Connection::open(path)?;
            let counting = Arc::clone(&counting);
            conn.progress_handler(
                1,
                Some(move || {
                    counting.fetch_add(1, Ordering::Relaxed);
                    false
                }),
            )?;
            Ok(conn)
        });
        let lock = forge_store::DataLock::acquire(directory.path()).expect("hold the data folder");
        let store = Store::open_restoring_in(
            &lock,
            forge_store::Environment {
                connections,
                ..forge_store::Environment::system()
            },
        )
        .expect("open the counted store");
        Self {
            _directory: directory,
            _lock: lock,
            store,
            steps,
        }
    }

    async fn steps_of<T>(&self, work: impl Future<Output = T>) -> (u64, T) {
        let before = self.steps.load(Ordering::Relaxed);
        let output = work.await;
        (self.steps.load(Ordering::Relaxed) - before, output)
    }
}

#[tokio::test]
async fn a_worker_page_skips_newer_threads_instead_of_rescanning_them() {
    use forge_store::discovery::Query;
    let counted = Counted::open();
    let store = &counted.store;
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/agents".into(),
            name: None,
        })
        .await
        .expect("create a project");
    let create = |title| {
        store.create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id.clone(),
            config: EngineConfig::new(EngineId::Codex),
            title,
            parent_thread_id: None,
            spawned_by: None,
        })
    };
    let first = create(Some("Only deployment".into()))
        .await
        .expect("create the oldest thread");
    let second = create(None).await.expect("create the second thread");
    let third = create(None).await.expect("create the third thread");
    create(None).await.expect("create the fourth thread");
    let query = Query {
        project: Some(project.id.clone()),
        archived: Some(false),
        limit: 2,
        ..Query::default()
    };
    let page = store
        .discover_workers(query.clone())
        .await
        .expect("list workers");
    assert_eq!(page.workers[1].thread.id, third.id);
    let older = Query {
        cursor: Some(
            serde_json::from_str(&page.next_cursor.expect("more threads"))
                .expect("read the cursor"),
        ),
        ..query
    };
    let (before, page) = counted
        .steps_of(store.discover_workers(older.clone()))
        .await;
    let page = page.expect("list older workers");
    assert_eq!(page.workers[0].thread.id, second.id);
    assert_eq!(page.workers[1].thread.id, first.id);
    for _ in 0..128 {
        create(None).await.expect("start more threads");
    }
    let (after, page) = counted
        .steps_of(store.discover_workers(older.clone()))
        .await;
    let page = page.expect("return to the same page");
    assert_eq!(page.workers[0].thread.id, second.id);
    assert_eq!(page.workers[1].thread.id, first.id);
    assert!(page.next_cursor.is_none());
    assert!(
        after < 2 * before,
        "new conversations raised the cost of the same page from {before} to {after} steps"
    );
    let newest = create(Some("New deployment".into()))
        .await
        .expect("create a recent match");
    let filtered = store
        .discover_workers(Query {
            cursor: None,
            title: "DEPLOYMENT".into(),
            ..older
        })
        .await
        .expect("find an older match outside the newest page");
    assert_eq!(filtered.workers.len(), 2);
    assert_eq!(filtered.workers[0].thread.id, newest.id);
    assert_eq!(filtered.workers[1].thread.id, first.id);
    assert!(filtered.next_cursor.is_none());
}

fn report(name: &str, measured: u64, budget: &Budget) {
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        use std::io::Write as _;
        let mut summary = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .expect("the job summary opens for appending");
        writeln!(
            summary,
            "| Budget | Measured | Limit |\n| --- | ---: | ---: |\n| `{name}` | {measured} | {} |",
            budget.limit
        )
        .expect("the job summary accepts the store budget");
    }
    assert!(
        measured <= budget.limit,
        "{name} measured {measured} against a budget of {}: {}",
        budget.limit,
        budget.reason
    );
}

#[tokio::test]
async fn activity_finds_a_live_run_in_finished_history_without_walking_the_history() {
    use artisan_api::{Run, RunOutcome, RunState, Seat, Usage};

    const RUNS: u64 = 1_000;
    let counted = Counted::open();
    let store = &counted.store;
    let thread = thread(store).await;
    let completed = Run {
        config: None,
        id: RunId::new(),
        thread_id: thread.clone(),
        engine: EngineId::Codex,
        model: None,
        input_cutoff: 0,
        state: RunState::Finished {
            outcome: RunOutcome::Done,
            error: None,
            ended_at: 2,
        },
        usage: Usage::default(),
        session_id: None,
        seq: 0,
        started_at: 1,
        continuation: None,
        seat: Seat::Primary,
    };
    for position in 0..RUNS {
        let run = if position == RUNS / 2 {
            Run {
                state: RunState::Running,
                ..completed.clone()
            }
        } else {
            Run {
                id: RunId::new(),
                ..completed.clone()
            }
        };
        store.upsert_run(run).await.unwrap();
    }
    let initial = store.activity().await.unwrap();
    assert_eq!(initial.running, 1);
    store.mark_unread(&thread).await.unwrap();
    let (steps, current) = counted.steps_of(store.activity()).await;
    let current = current.unwrap();
    assert_eq!((current.running, current.stopped), (1, 0));
    assert!(
        steps < RUNS,
        "checking the live run took {steps} SQLite steps"
    );

    store.upsert_run(completed).await.unwrap();
    let (steps, finished) = counted.steps_of(store.activity()).await;
    let finished = finished.unwrap();
    assert_eq!((finished.running, finished.stopped), (0, 1));
    assert!(
        steps < RUNS,
        "checking the stopped thread took {steps} SQLite steps"
    );
}

async fn thread(store: &Store) -> ThreadId {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/budget".into(),
            name: None,
        })
        .await
        .expect("create the project");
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
        .expect("create the thread")
        .id
}

fn item(thread: &ThreadId, run: &RunId, kind: ItemKind) -> NewItem {
    NewItem {
        id: ItemId::new(),
        thread_id: thread.clone(),
        run_id: Some(run.clone()),
        parent_id: None,
        native_id: None,
        status: Status::Done,
        kind,
    }
}

fn running(thread: &ThreadId, id: RunId) -> Run {
    Run {
        config: None,
        id,
        thread_id: thread.clone(),
        engine: EngineId::Codex,
        model: None,
        input_cutoff: 0,
        state: artisan_api::RunState::Running,
        usage: artisan_api::Usage::default(),
        session_id: None,
        seq: 0,
        started_at: 1,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

#[tokio::test]
async fn replay_counts_surviving_changes_and_skips_loading_an_overflowing_backlog() {
    const REPLIES: usize = 64;
    const LIMIT: usize = REPLIES + 3;
    let counted = Counted::open();
    let store = &counted.store;
    let thread = thread(store).await;
    let run = RunId::from("finished");
    for _ in 0..REPLIES {
        store
            .upsert_item(item(&thread, &run, reply("Done")))
            .await
            .expect("store the reply");
    }
    for theme in ["dark", "light"] {
        store
            .set_setting("theme".into(), theme.into())
            .await
            .expect("change the theme");
    }
    let (replay_steps, replay) = counted
        .steps_of(store.changes_since_scoped(0, LIMIT, true, Some(thread.clone())))
        .await;
    let changes = replay
        .expect("read the backlog")
        .expect("the project, thread, replies and latest setting fit exactly");
    assert_eq!(changes.len(), LIMIT);
    assert_eq!(changes.last().expect("the setting").seq, Some(store.head()));

    let (reset_steps, reset) = counted
        .steps_of(store.changes_since_scoped(0, LIMIT - 1, true, Some(thread)))
        .await;
    assert_eq!(reset.expect("check the backlog"), None);
    assert!(
        reset_steps * 4 < replay_steps,
        "rejecting the backlog took {reset_steps} SQLite steps against {replay_steps} to replay it"
    );
}

#[tokio::test]
async fn thread_pages_read_only_the_last_started_run_in_each_history() {
    let name = "thread_page_steps_across_run_history";
    let budget = budget(name);
    let counted = Counted::open();
    let store = &counted.store;
    let recovered = thread(store).await;
    let failing = thread(store).await;
    let empty = thread(store).await;
    let finish = async |thread: &ThreadId, outcome| {
        let mut run = running(thread, RunId::new());
        run.finish(outcome, None, 2).unwrap();
        store.upsert_run(run).await.unwrap()
    };
    let mut old = finish(&recovered, RunOutcome::Failed).await;
    let failed = finish(&failing, RunOutcome::Failed).await;
    for _ in 1..100 {
        finish(&recovered, RunOutcome::Failed).await;
    }
    let latest = finish(&recovered, RunOutcome::Done).await;
    old.usage.input = 100;
    store.upsert_run(old).await.unwrap();

    store
        .threads_page(ThreadsQuery::default())
        .await
        .expect("warm the read connection");
    let (steps, (full, compact)) = counted
        .steps_of(async {
            let full = store.threads_page(ThreadsQuery::default()).await.unwrap();
            let compact = store
                .threads_page_compact(ThreadsQuery::default())
                .await
                .unwrap();
            (full, compact)
        })
        .await;
    assert!(full.threads.iter().any(|thread| thread.id == empty));
    assert_eq!(full.threads, compact.threads);
    let mut expected = [failed.clone(), latest];
    expected.sort_unstable_by(|a, b| a.thread_id.cmp(&b.thread_id));
    assert_eq!(full.runs, expected);
    assert_eq!(compact.runs, [failed]);
    report(name, steps, &budget);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn collapsed_work_costs_the_same_however_much_of_it_is_hidden() {
    const HIDDEN: usize = 2_000;
    let budget = budget("transcript_rows_steps_across_hidden_work");
    let counted = Counted::open();
    let store = &counted.store;
    let thread = thread(store).await;
    let run = RunId::from("finished");
    store
        .upsert_item(item(&thread, &run, prompt("Fix the build")))
        .await
        .expect("store the prompt");
    for _ in 0..HIDDEN {
        store
            .upsert_item(item(&thread, &run, successful_shell("cargo test")))
            .await
            .expect("store hidden work");
    }
    store
        .upsert_item(item(&thread, &run, reply("Fixed")))
        .await
        .expect("store the reply");
    let query = ItemsQuery {
        before: Some(u64::MAX >> 1),
        after: None,
        limit: Some(100),
    };
    store
        .transcript_rows(&thread, query.clone())
        .await
        .expect("open a read connection");
    let (steps, page) = counted
        .steps_of(store.transcript_rows(&thread, query))
        .await;
    let page = page.expect("read the transcript");
    assert_eq!(page.items.len(), 2);
    assert_eq!(
        page.work.iter().map(|span| span.count).collect::<Vec<_>>(),
        [u32::try_from(HIDDEN).expect("the hidden work fits a count")]
    );
    report("transcript_rows_steps_across_hidden_work", steps, &budget);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_of_live_work_does_not_visit_the_rest_of_the_run() {
    let name = "transcript_steps_across_live_work";
    let budget = budget(name);
    let counted = Counted::open();
    let store = &counted.store;
    let thread = thread(store).await;
    let run = RunId::from("active");
    store
        .upsert_run(running(&thread, run.clone()))
        .await
        .expect("start the run");
    let mut first = None;
    for _ in 0..22 {
        let compaction = ItemKind::Compaction {
            summary: None,
            tokens_before: None,
            tokens_after: None,
            switch: None,
        };
        let label = store
            .upsert_item(item(&thread, &run, compaction))
            .await
            .expect("store a compaction");
        first.get_or_insert(label.position);
        for _ in 0..64 {
            store
                .upsert_item(item(&thread, &run, successful_shell("cargo test")))
                .await
                .expect("store a command");
        }
    }
    for after in [None, first] {
        let query = ItemsQuery {
            before: None,
            after,
            limit: Some(40),
        };
        store
            .transcript_rows(
                &thread,
                ItemsQuery {
                    limit: Some(1),
                    ..query.clone()
                },
            )
            .await
            .expect("warm the connection without caching the requested tail");
        let (steps, page) = counted
            .steps_of(store.transcript_rows(&thread, query))
            .await;
        let page = page.expect("read the nearest commands");
        assert!(page.more && page.work.is_empty());
        assert_eq!(page.items.len(), 40);
        assert!(
            page.items
                .iter()
                .all(|item| matches!(item.kind, ItemKind::Tool { .. }))
        );
        assert!(steps > 0, "the page was served from the cache");
        report(name, steps, &budget);
    }
}

#[tokio::test]
async fn collecting_owned_images_does_not_walk_the_message_history() {
    const MESSAGES: u64 = 512;
    let counted = Counted::open();
    let store = &counted.store;
    let thread = thread(store).await;
    let run = RunId::from("finished");
    let bytes = webp::Encoder::from_rgb(&[9, 8, 7], 1, 1)
        .encode_lossless()
        .to_vec();
    let blob = store.put_blob(bytes).await.expect("store the image").hash;
    let path = store.blob_path(&blob).expect("find the image");
    let image = ItemKind::Image {
        blob,
        caption: None,
        source: artisan_api::ImageSource::Reply,
    };
    store
        .upsert_item(item(&thread, &run, image))
        .await
        .expect("save the reply image");
    std::fs::File::options()
        .write(true)
        .open(&path)
        .expect("open the image")
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_hours(2))
        .expect("age the image beyond the grace period");
    let (before, collection) = counted.steps_of(store.gc_blobs()).await;
    assert_eq!(
        collection.expect("collect images"),
        forge_store::BlobCollection::Removed(0)
    );

    for _ in 0..MESSAGES {
        store
            .upsert_item(item(&thread, &run, prompt("Next")))
            .await
            .expect("save a message");
    }

    let (after, collection) = counted.steps_of(store.gc_blobs()).await;

    assert_eq!(
        collection.expect("collect images"),
        forge_store::BlobCollection::Removed(0)
    );
    assert!(path.is_file(), "the reply still shows its image");
    assert!(
        after < before + MESSAGES,
        "the sweep grew from {before} to {after} SQLite steps after {MESSAGES} unrelated messages"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_inspector_refresh_costs_the_same_however_many_prompts_came_before() {
    const PROMPTS: usize = 600;
    let budget = budget("inspector_refresh_steps_with_a_known_outline");
    let counted = Counted::open();
    let store = &counted.store;
    let thread = thread(store).await;
    let run = RunId::from("finished");
    for index in 0..PROMPTS {
        store
            .upsert_item(item(&thread, &run, prompt(format!("Prompt {index}"))))
            .await
            .expect("store a prompt");
    }
    let known = store
        .inspector_since(&thread, None)
        .await
        .expect("read the full outline")
        .outline_revision;
    store
        .upsert_item(item(&thread, &run, reply("Working")))
        .await
        .expect("store a reply");
    let (steps, summary) = counted
        .steps_of(store.inspector_since(&thread, Some(known)))
        .await;
    let summary = summary.expect("refresh the inspector");
    assert_eq!(summary.outline_revision, known);
    assert_eq!(summary.outline, <[artisan_api::OutlineEntry; 0]>::default());
    report(
        "inspector_refresh_steps_with_a_known_outline",
        steps,
        &budget,
    );
}

#[tokio::test]
async fn finding_the_latest_file_read_skips_earlier_reads_of_the_same_path() {
    let name = "latest_file_read_steps_across_earlier_reads";
    let budget = budget(name);
    let counted = Counted::open();
    let store = &counted.store;
    let thread = thread(store).await;
    let run = RunId::from("finished");
    let read = ItemKind::Tool {
        tool: ToolKind::Read {
            path: "src/main.rs".into(),
            range: None,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    for _ in 0..2_000 {
        store
            .upsert_item(item(&thread, &run, read.clone()))
            .await
            .expect("save an earlier read");
    }
    let latest = store
        .upsert_item(item(&thread, &run, read))
        .await
        .expect("save the latest read");
    let find = || store.recall_touching(forge_store::RecallScope::default(), "src".into(), 1);
    find().await.expect("open a read connection");
    let (steps, page) = counted.steps_of(find()).await;
    let touches = page.expect("find the latest read");
    assert_eq!(touches.len(), 1);
    assert_eq!(touches[0].item_id, latest.id);
    report(name, steps, &budget);
}
