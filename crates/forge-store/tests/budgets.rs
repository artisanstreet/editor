use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, ItemsQuery, Phase,
    ProjectId, RunId, Status, ThreadId, ToolKind,
};
use forge_store::{NewItem, Store};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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

fn prompt(text: &str) -> ItemKind {
    ItemKind::UserMessage {
        text: text.into(),
        images: Vec::new(),
        steer: false,
        from_agent: None,
        sender: None,
    }
}

fn shell() -> ItemKind {
    ItemKind::Tool {
        tool: ToolKind::Shell {
            command: "cargo test".into(),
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

fn reply(text: &str) -> ItemKind {
    ItemKind::AssistantMessage {
        text: text.into(),
        phase: Phase::Final,
    }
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
            .upsert_item(item(&thread, &run, shell()))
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
        .upsert_run(artisan_api::Run {
            config: None,
            id: run.clone(),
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
        })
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
                .upsert_item(item(&thread, &run, shell()))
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
            .upsert_item(item(&thread, &run, prompt(&format!("Prompt {index}"))))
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
