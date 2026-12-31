use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ProjectId, ThreadId, ThreadWindow,
    ThreadsQuery, UpdateThread,
};
use forge_store::{
    CreateProjectFailure, CreateThreadError, MAX_CONFIG_BYTES, MAX_LIVE_PROJECTS,
    MAX_PROJECT_NAME_BYTES, MAX_PROJECT_PATH_BYTES, MAX_TITLE_BYTES, ReplaceTitleFailure,
    STATE_BYTES, Store, UpdateThreadFailure,
};
use std::collections::HashSet;

fn project(path: &str) -> CreateProject {
    CreateProject {
        id: ProjectId::new(),
        path: path.into(),
        name: None,
    }
}

fn thread(project: &ProjectId) -> CreateThread {
    CreateThread {
        id: ThreadId::new(),
        project_id: project.clone(),
        config: EngineConfig::new(EngineId::Claude),
        title: Some("t".repeat(MAX_TITLE_BYTES)),
        parent_thread_id: None,
        spawned_by: None,
    }
}

fn oversized_config() -> EngineConfig {
    let mut config = EngineConfig::new(EngineId::Claude);
    config.options.insert(
        "note".to_owned(),
        serde_json::Value::String("o".repeat(MAX_CONFIG_BYTES)),
    );
    config
}

#[tokio::test]
async fn a_retried_thread_selects_its_saved_project_even_if_the_request_changed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let first = store.create_project(project("/work/a")).await.unwrap();
    let second = store.create_project(project("/work/b")).await.unwrap();
    let mut request = thread(&first.id);
    store.create_editor_thread(request.clone()).await.unwrap();
    let before = store.commits();
    store.create_editor_thread(thread(&first.id)).await.unwrap();
    assert_eq!(store.commits() - before, 1);
    store
        .create_editor_thread(thread(&second.id))
        .await
        .unwrap();
    assert_eq!(
        store.setting(artisan_api::LAST_PROJECT_KEY).await.unwrap(),
        Some(serde_json::json!(second.id))
    );
    request.project_id = second.id;
    let saved = store.create_editor_thread(request).await.unwrap();
    assert_eq!(saved.project_id, first.id);
    assert_eq!(
        store.setting(artisan_api::LAST_PROJECT_KEY).await.unwrap(),
        Some(serde_json::json!(first.id))
    );
}

#[tokio::test]
async fn the_starting_state_fits_the_editor_and_pages_the_threads_it_leaves_out() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let mut created = HashSet::new();
    for _ in 0..230 {
        created.insert(store.create_thread(thread(&project.id)).await.unwrap().id);
    }

    let state = store.state().await.unwrap();
    let shipped = serde_json::to_vec(&state.threads).unwrap().len();
    assert!(
        shipped <= STATE_BYTES,
        "the starting state ships {shipped} bytes of threads"
    );
    for thread in state.threads {
        assert!(
            created.remove(&thread.id),
            "duplicate or unexpected thread {}",
            thread.id
        );
    }
    assert!(!created.is_empty(), "some threads are left for paging");

    let mut cursor = state
        .threads_next
        .expect("the state says where the rest starts");
    loop {
        let page = store
            .threads_page(ThreadsQuery {
                window: ThreadWindow::Before(cursor),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(
            !page.threads.is_empty(),
            "a continuation page must make progress"
        );
        for thread in page.threads {
            assert!(
                created.remove(&thread.id),
                "duplicate or unexpected thread {}",
                thread.id
            );
        }
        let Some(next) = page.next else { break };
        cursor = next;
    }
    assert!(
        created.is_empty(),
        "threads missing after paging: {created:?}"
    );
}

#[tokio::test]
async fn a_message_only_loads_possible_titles_in_order_of_activity() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let mut wanted = Vec::new();
    for title in ["設定", "Q&A", "設定の変更", "q&a", "設定", "変更"] {
        let mut request = thread(&project.id);
        request.title = Some(title.to_owned());
        let created = store.create_thread(request).await.unwrap();
        if matches!(title, "設定" | "Q&A" | "設定の変更") {
            wanted.push((created.id, title.to_owned()));
        }
    }
    wanted.reverse();
    let message = "変更 @設定の変更, then @Q&A!";
    assert_eq!(store.thread_titles(Some(message)).await.unwrap(), wanted);
}

#[tokio::test]
async fn a_thread_title_or_config_past_its_limit_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let mut titled = thread(&project.id);
    titled.title = Some("t".repeat(MAX_TITLE_BYTES + 1));
    let error = store.create_thread(titled).await.unwrap_err();
    assert!(
        matches!(error, CreateThreadError::TitleTooLong { .. }),
        "{error:?}"
    );
    let mut configured = thread(&project.id);
    configured.config = oversized_config();
    let error = store.create_thread(configured).await.unwrap_err();
    assert!(
        matches!(error, CreateThreadError::ConfigTooLarge { .. }),
        "{error:?}"
    );

    let kept = store.create_thread(thread(&project.id)).await.unwrap();
    let error = store
        .update_thread(
            &kept.id,
            UpdateThread {
                title: Some("t".repeat(MAX_TITLE_BYTES + 1)),
                ..UpdateThread::default()
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(*error.cause, UpdateThreadFailure::TitleTooLong { .. }),
        "{error:?}"
    );
    let error = store
        .update_thread(
            &kept.id,
            UpdateThread {
                config: Some(oversized_config()),
                ..UpdateThread::default()
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(*error.cause, UpdateThreadFailure::ConfigTooLarge { .. }),
        "{error:?}"
    );
    let error = store
        .replace_thread_title(
            &kept.id,
            kept.title.clone(),
            "t".repeat(MAX_TITLE_BYTES + 1),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(*error.cause, ReplaceTitleFailure::TooLong { .. }),
        "{error:?}"
    );
    assert_eq!(store.thread(&kept.id).await.unwrap().unwrap(), kept);
}

#[tokio::test]
async fn a_project_with_an_oversized_path_or_name_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let long_path = format!("/{}", "p".repeat(MAX_PROJECT_PATH_BYTES));
    let error = store.create_project(project(&long_path)).await.unwrap_err();
    assert!(
        matches!(*error.cause, CreateProjectFailure::PathTooLong { .. }),
        "{error:?}"
    );
    let mut named = project("/work/app");
    named.name = Some("n".repeat(MAX_PROJECT_NAME_BYTES + 1));
    let error = store.create_project(named).await.unwrap_err();
    assert!(
        matches!(*error.cause, CreateProjectFailure::NameTooLong { .. }),
        "{error:?}"
    );
    assert_eq!(
        store.state().await.unwrap().projects,
        <[artisan_api::Project; 0]>::default()
    );
}

#[tokio::test]
async fn projects_past_the_limit_are_refused_until_one_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut first = None;
    for index in 0..MAX_LIVE_PROJECTS {
        let made = store
            .create_project(project(&format!("/work/{index}")))
            .await
            .unwrap();
        first.get_or_insert(made);
    }
    let error = store
        .create_project(project("/work/extra"))
        .await
        .unwrap_err();
    assert!(
        matches!(*error.cause, CreateProjectFailure::TooMany { .. }),
        "{error:?}"
    );
    let first = first.unwrap();
    let retry = CreateProject {
        id: first.id.clone(),
        path: "/work/other".into(),
        name: Some("Reassigned".into()),
    };
    let at_limit = store.head();
    assert_eq!(store.create_project(retry.clone()).await.unwrap(), first);
    assert_eq!(store.head(), at_limit);
    let removed = store.remove_project(&first.id).await.unwrap().unwrap();
    let after_removal = store.head();
    assert_eq!(
        store.remove_project(&first.id).await.unwrap().unwrap(),
        removed
    );
    assert_eq!(store.create_project(retry).await.unwrap(), removed);
    assert_eq!(store.head(), after_removal);
    store.create_project(project("/work/extra")).await.unwrap();
}

#[tokio::test]
async fn the_starting_state_carries_an_unread_thread_older_than_its_first_page() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let create = || CreateThread {
        id: ThreadId::new(),
        project_id: project.id.clone(),
        config: EngineConfig::new(EngineId::Claude),
        title: None,
        parent_thread_id: None,
        spawned_by: None,
    };
    let unread = store.create_thread(create()).await.unwrap().id;
    store.mark_unread(&unread).await.unwrap();
    for _ in 0..210 {
        store.create_thread(create()).await.unwrap();
    }
    let state = store.state().await.unwrap();
    assert!(
        state.threads.iter().any(|thread| thread.id == unread),
        "the inbox shows the unread thread without paging the whole history"
    );
}

#[tokio::test]
async fn startup_merges_old_pins_without_walking_read_or_unread_history() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let create = || CreateThread {
        title: None,
        ..thread(&project.id)
    };
    let marked = store.create_thread(create()).await.unwrap();
    store.mark_unread(&marked.id).await.unwrap();
    let active = store.create_thread(create()).await.unwrap();
    let run = store
        .upsert_run(artisan_api::Run {
            state: artisan_api::RunState::Running,
            ..finished_run(&active.id, artisan_api::RunOutcome::Done, None)
        })
        .await
        .unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    let template = serde_json::to_string(&marked).unwrap();
    let add = |from: u64, to: u64, unread: bool| {
        conn.execute(
            include_str!("threads/history.sql"),
            rusqlite::params![template, from, to, unread],
        )
        .unwrap();
    };
    add(1_001, 1_100, true);
    let sparse = store.state_compact().await.unwrap();
    assert_eq!(sparse.threads.len(), 102);
    assert_eq!(sparse.threads[100].id, active.id);
    assert_eq!(sparse.threads[101].id, marked.id);
    assert_eq!(sparse.runs, [run]);

    let page = serde_json::to_string(
        &sparse.threads[..100]
            .iter()
            .map(|thread| &thread.id)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let pin_steps = || {
        let mut pins = conn
            .prepare(include_str!("../src/sql/state/pinned_threads.sql"))
            .unwrap();
        pins.query_map((&page, 200), |_| Ok(()))
            .unwrap()
            .collect::<rusqlite::Result<()>>()
            .unwrap();
        pins.get_status(rusqlite::StatementStatus::VmStep)
    };
    let sparse_steps = pin_steps();
    add(10, 499, false);
    assert_eq!(pin_steps(), sparse_steps);
    assert_eq!(store.state_compact().await.unwrap().threads, sparse.threads);

    add(800, 1_000, true);
    conn.execute_batch(include_str!("threads/drop_unread_index.sql"))
        .unwrap();
    let replacement = Store::join(dir.path()).unwrap();
    conn.execute_batch(include_str!("read/analyze.sql"))
        .unwrap();
    let dense = replacement.state_compact().await.unwrap();
    assert_eq!(dense.threads.len(), 300);
    assert_eq!(dense.threads[100].activity_seq, 1_000);
    assert_eq!(dense.threads[299].activity_seq, 801);
    let dense_steps = pin_steps();
    add(500, 799, true);
    assert_eq!(pin_steps(), dense_steps);
    assert_eq!(
        replacement.state_compact().await.unwrap().threads,
        dense.threads
    );
}

#[tokio::test]
async fn state_and_thread_pages_exclude_child_threads_and_global_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let parent = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id.clone(),
            config: EngineConfig::new(EngineId::Claude),
            title: Some("Parent thread".into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let child = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id.clone(),
            config: EngineConfig::new(EngineId::Claude),
            title: Some("Child thread".into()),
            parent_thread_id: Some(parent.id.clone()),
            spawned_by: None,
        })
        .await
        .unwrap();
    store
        .set_setting(
            "global_prompt".into(),
            serde_json::Value::String("very long global prompt".into()),
        )
        .await
        .unwrap();

    store
        .set_setting("theme".into(), serde_json::json!("dark"))
        .await
        .unwrap();
    let state = store.state_compact().await.unwrap();
    let sidebar = store
        .workspace(forge_store::WorkspaceQuery::Sidebar)
        .await
        .unwrap();
    assert!(sidebar.snapshot.settings.is_empty());
    assert_eq!(sidebar.snapshot.threads, state.threads);
    assert_eq!(sidebar.snapshot.projects, state.projects);
    assert_eq!(state.settings["theme"], "dark");
    assert!(state.threads.iter().any(|listed| listed.id == parent.id));
    assert!(!state.threads.iter().any(|listed| listed.id == child.id));
    assert!(!state.settings.contains_key("global_prompt"));
    assert_eq!(
        store.setting("global_prompt").await.unwrap(),
        Some(serde_json::Value::String("very long global prompt".into()))
    );

    let page = store
        .threads_page_compact(ThreadsQuery::default())
        .await
        .unwrap();
    assert_eq!(page.threads.len(), 1);
    assert_eq!(page.threads[0].id, parent.id);
}

fn finished_run(
    thread_id: &ThreadId,
    outcome: artisan_api::RunOutcome,
    context_used: Option<u64>,
) -> artisan_api::Run {
    artisan_api::Run {
        id: artisan_api::RunId::new(),
        thread_id: thread_id.clone(),
        engine: EngineId::Claude,
        model: Some("claude-opus".into()),
        config: Some(EngineConfig::new(EngineId::Claude)),
        input_cutoff: 0,
        state: artisan_api::RunState::Finished {
            outcome,
            error: (outcome == artisan_api::RunOutcome::Failed).then(|| "boom".into()),
            ended_at: 200,
        },
        usage: artisan_api::Usage {
            context_used,
            context_window: context_used.map(|_| 200_000),
            ..artisan_api::Usage::default()
        },
        session_id: Some("sess".into()),
        seq: 0,
        started_at: 100,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

#[tokio::test]
async fn a_run_without_items_keeps_only_its_own_project_busy_until_it_ends() {
    use artisan_api::{RunOutcome, RunState};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let app = store.create_project(project("/work/app")).await.unwrap();
    let other = store.create_project(project("/work/other")).await.unwrap();
    let thread = store.create_thread(thread(&app.id)).await.unwrap();
    let mut run = finished_run(&thread.id, RunOutcome::Done, None);
    run.state = RunState::Running;
    let mut live = store.upsert_run(run).await.unwrap();
    assert!(store.has_active_threads(&app.id).await.unwrap());
    assert!(!store.has_active_threads(&other.id).await.unwrap());
    live.finish(RunOutcome::Done, None, 200).unwrap();
    store.upsert_run(live).await.unwrap();
    assert!(!store.has_active_threads(&app.id).await.unwrap());
}

#[tokio::test]
async fn an_agent_call_distinguishes_a_missing_sender_from_a_missing_destination() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let app = store.create_project(project("/work/app")).await.unwrap();
    let caller = store.create_thread(thread(&app.id)).await.unwrap();
    let target = store.create_thread(thread(&app.id)).await.unwrap();
    let gone = ThreadId::new();
    assert!(
        store
            .thread_pair(&gone, &target.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(store.thread_pair(&gone, &gone).await.unwrap().is_none());
    let (sender, destination) = store.thread_pair(&caller.id, &gone).await.unwrap().unwrap();
    assert_eq!(sender.id, caller.id);
    assert!(destination.is_none());
    for id in [&target.id, &caller.id] {
        let (sender, destination) = store.thread_pair(&caller.id, id).await.unwrap().unwrap();
        assert_eq!(sender.id, caller.id);
        assert_eq!(&destination.unwrap().id, id);
    }
}

#[tokio::test]
async fn a_handoff_uses_the_parents_latest_session_even_when_another_thread_ran_more_recently() {
    use artisan_api::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let parent = store.create_thread(thread(&project.id)).await.unwrap();
    let other = store.create_thread(thread(&project.id)).await.unwrap();
    assert!(
        store
            .thread_with_latest_run(&ThreadId::new())
            .await
            .unwrap()
            .is_none()
    );
    let (loaded, latest) = store
        .thread_with_latest_run(&parent.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(loaded.id, parent.id);
    assert!(latest.is_none());

    store
        .upsert_run(finished_run(&parent.id, RunOutcome::Done, None))
        .await
        .unwrap();
    let last = store
        .upsert_run(finished_run(&parent.id, RunOutcome::Failed, None))
        .await
        .unwrap();
    store
        .upsert_run(finished_run(&other.id, RunOutcome::Done, None))
        .await
        .unwrap();
    let before = store.read_count();
    let (loaded, latest) = store
        .thread_with_latest_run(&parent.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(store.read_count() - before, 1);
    assert_eq!(loaded.id, parent.id);
    assert_eq!(latest.unwrap().id, last.id);
}

#[tokio::test]
async fn a_child_uses_its_parents_latest_seat_only_until_its_own_first_run() {
    use artisan_api::RunOutcome;
    use forge_store::LaunchRun;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let parent = store.create_thread(thread(&project.id)).await.unwrap();
    let mut request = thread(&project.id);
    request.parent_thread_id = Some(parent.id.clone());
    let child = store.create_thread(request).await.unwrap();
    assert!(
        store
            .child_launch_run(&child.id, &parent.id)
            .await
            .unwrap()
            .is_none()
    );
    store
        .upsert_run(finished_run(&parent.id, RunOutcome::Done, None))
        .await
        .unwrap();
    let inherited = store
        .upsert_run(finished_run(&parent.id, RunOutcome::Failed, None))
        .await
        .unwrap();
    let task = store
        .upsert_item(forge_store::NewItem {
            id: artisan_api::ItemId::new(),
            thread_id: parent.id.clone(),
            run_id: Some(inherited.id.clone()),
            parent_id: None,
            native_id: Some("watch".to_owned()),
            status: artisan_api::Status::Running,
            kind: artisan_api::ItemKind::Tool {
                tool: artisan_api::ToolKind::Shell {
                    command: "watch".into(),
                    cwd: None,
                    background: true,
                    watch: false,
                },
                title: None,
                output: None,
                exit_code: None,
                approval: None,
            },
        })
        .await
        .unwrap();
    let inputs = store.launch_inputs(&parent.id, None).await.unwrap();
    assert!(matches!(inputs.history, Some(LaunchRun::Previous(run)) if run.id == inherited.id));
    assert_eq!(inputs.carried.len(), 1);
    assert_eq!(inputs.carried[0].id, task.id);
    let before = store.read_count();
    let inputs = store
        .launch_inputs(&child.id, Some(&parent.id))
        .await
        .unwrap();
    assert_eq!(store.read_count() - before, 1);
    assert!(inputs.carried.is_empty());
    let history = inputs.history;
    assert!(matches!(history, Some(LaunchRun::Parent(run)) if run.id == inherited.id));
    let own = store
        .upsert_run(finished_run(&child.id, RunOutcome::Done, None))
        .await
        .unwrap();
    store
        .upsert_run(finished_run(&parent.id, RunOutcome::Done, None))
        .await
        .unwrap();
    let history = store.child_launch_run(&child.id, &parent.id).await.unwrap();
    assert!(matches!(history, Some(LaunchRun::Previous(run)) if run.id == own.id));
}

#[tokio::test]
async fn compact_state_omits_done_runs_and_transcript_tail_supplies_the_latest_run() {
    use artisan_api::{ItemId, ItemKind, ItemsQuery, PlanStep, RunOutcome, Status, StepStatus};
    use forge_store::NewItem;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let done_thread = store.create_thread(thread(&project.id)).await.unwrap();
    let failed_thread = store.create_thread(thread(&project.id)).await.unwrap();
    let done_run = store
        .upsert_run(finished_run(
            &done_thread.id,
            RunOutcome::Done,
            Some(12_000),
        ))
        .await
        .unwrap();
    let failed_run = store
        .upsert_run(finished_run(&failed_thread.id, RunOutcome::Failed, None))
        .await
        .unwrap();

    let compact = store.state_compact().await.unwrap();
    assert!(!compact.runs.iter().any(|run| run.id == done_run.id));
    assert!(compact.runs.iter().any(|run| run.id == failed_run.id));

    let legacy = store.state().await.unwrap();
    assert!(legacy.runs.iter().any(|run| run.id == done_run.id));
    assert!(legacy.runs.iter().any(|run| run.id == failed_run.id));

    let transcript = store
        .transcript_rows(
            &done_thread.id,
            ItemsQuery {
                before: None,
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    assert!(transcript.runs.iter().any(|run| run.id == done_run.id));

    store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: done_thread.id.clone(),
            run_id: Some(done_run.id.clone()),
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::Plan {
                steps: artisan_api::Collection::Inline(vec![PlanStep {
                    text: "Done step".into(),
                    status: StepStatus::Done,
                }]),
                proposal: None,
                approval: None,
            },
        })
        .await
        .unwrap();
    store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: done_thread.id.clone(),
            run_id: Some(done_run.id.clone()),
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::UserMessage {
                text: "Next question".into(),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: None,
            },
        })
        .await
        .unwrap();
    let inspector = store.inspector(&done_thread.id).await.unwrap();
    assert!(inspector.plan.inline().is_some_and(<[PlanStep]>::is_empty));
}

fn explain_plan(conn: &rusqlite::Connection, sql: &str) -> Vec<String> {
    let explain = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn.prepare(&explain).expect("prepare EXPLAIN QUERY PLAN");
    stmt.query_map(["parent-thread"], |row| row.get::<_, String>(3))
        .expect("query EXPLAIN QUERY PLAN")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("collect EXPLAIN QUERY PLAN rows")
}

#[tokio::test]
async fn worker_discovery_keeps_live_and_waiting_threads_distinct_across_archives() {
    use forge_store::discovery::Query;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/app")).await.unwrap();
    let parent = store.create_thread(thread(&project.id)).await.unwrap();
    let child = spawn_bench_agent(&store, &parent.id, &project.id).await;
    let agent = store
        .thread(&child)
        .await
        .unwrap()
        .unwrap()
        .spawned_by
        .unwrap();
    store
        .update_thread(
            &child,
            UpdateThread {
                archived: Some(true),
                ..UpdateThread::default()
            },
        )
        .await
        .unwrap();
    for target in [agent.to_string(), child.to_string()] {
        let result = store
            .discover_workers(Query {
                include_agents: true,
                target: Some(target),
                limit: 2,
                ..Query::default()
            })
            .await
            .unwrap();
        assert_eq!(result.workers.len(), 1);
        assert_eq!(result.workers[0].thread.id, child);
        assert!(result.workers[0].thread.archived);
    }
    store
        .upsert_item(forge_store::NewItem {
            id: artisan_api::ItemId::new(),
            thread_id: parent.id.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: artisan_api::Status::AwaitingUser,
            kind: artisan_api::ItemKind::AssistantMessage {
                text: "Allow?".into(),
                phase: artisan_api::Phase::Final,
            },
        })
        .await
        .unwrap();
    let active = Query {
        include_agents: true,
        active: true,
        live_threads: vec![parent.id.clone(), child.clone()],
        limit: 2,
        ..Query::default()
    };
    let page = store.discover_workers(active.clone()).await.unwrap();
    assert_eq!(page.workers.len(), 2);
    assert!(page.next_cursor.is_none());
    let waiting = page.workers.iter().find(|w| w.awaiting_user).unwrap();
    assert_eq!(waiting.thread.id, parent.id);
    let visible = store
        .discover_workers(Query {
            archived: Some(false),
            live_threads: vec![child],
            ..active
        })
        .await
        .unwrap();
    assert_eq!(visible.workers.len(), 1);
    assert_eq!(visible.workers[0].thread.id, parent.id);
}

async fn spawn_bench_agent(store: &Store, parent: &ThreadId, project_id: &ProjectId) -> ThreadId {
    let agent = artisan_api::ItemId::new();
    let child = ThreadId::new();
    store
        .spawn_agent(
            forge_store::NewItem {
                id: agent.clone(),
                thread_id: parent.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: artisan_api::Status::Running,
                kind: artisan_api::ItemKind::Agent {
                    name: None,
                    description: "task".into(),
                    prompt: None,
                    agent_id: None,
                    context_used: None,
                    model: None,
                    background: false,
                    result: None,
                    label: None,
                    engine: Some(EngineId::Claude),
                    thread: Some(child.clone()),
                    machine: None,
                },
            },
            CreateThread {
                id: child.clone(),
                project_id: project_id.clone(),
                config: EngineConfig::new(EngineId::Claude),
                title: Some("child".into()),
                parent_thread_id: Some(parent.clone()),
                spawned_by: Some(agent),
            },
            artisan_api::SendMessage {
                id: artisan_api::ItemId::new(),
                text: "go".into(),
                images: Vec::new(),
                config: None,
                draft: None,
                steer: artisan_api::Steer::Queue,
            },
            forge_store::Acceptance::default(),
        )
        .await
        .expect("spawn benchmark agent");
    child
}

#[tokio::test]
async fn parent_snapshots_pair_each_child_with_its_task_and_skip_missing_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let app = store.create_project(project("/work/app")).await.unwrap();
    let parent = store.create_thread(thread(&app.id)).await.unwrap();
    let first = spawn_bench_agent(&store, &parent.id, &app.id).await;
    let missing = spawn_bench_agent(&store, &parent.id, &app.id).await;
    let last = spawn_bench_agent(&store, &parent.id, &app.id).await;
    let mut orphan = store.thread(&missing).await.unwrap().unwrap();
    orphan.spawned_by = Some(artisan_api::ItemId::new());
    rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .unwrap()
        .execute(
            include_str!("../src/sql/state/save_thread.sql"),
            rusqlite::params![
                missing.as_str(),
                orphan.seq,
                serde_json::to_string(&orphan).unwrap()
            ],
        )
        .unwrap();
    let snapshot = store.parent_agents_snapshot(&parent.id).await.unwrap();
    assert_eq!(snapshot.local.len(), 2);
    for (agent, expected) in snapshot.local.iter().zip([first, last]) {
        assert_eq!(agent.thread.id, expected);
        assert_eq!(agent.thread.spawned_by.as_ref(), Some(&agent.item.id));
        assert_eq!(agent.item.thread_id, parent.id);
    }
}

#[tokio::test]
async fn delegation_depth_stops_at_a_user_fork_or_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let app = store.create_project(project("/work/app")).await.unwrap();
    let root = store.create_thread(thread(&app.id)).await.unwrap();
    let agent = spawn_bench_agent(&store, &root.id, &app.id).await;
    let mut branch = thread(&app.id);
    branch.parent_thread_id = Some(agent);
    let fork = store.create_thread(branch).await.unwrap();
    let first = spawn_bench_agent(&store, &fork.id, &app.id).await;
    let second = spawn_bench_agent(&store, &first, &app.id).await;
    let third = spawn_bench_agent(&store, &second, &app.id).await;
    for (id, expected) in [(&fork.id, 0), (&first, 1), (&second, 2), (&third, 2)] {
        let before = store.read_count();
        let (found, depth) = store.thread_with_agent_depth(id, 2).await.unwrap().unwrap();
        assert_eq!(found.id, *id);
        assert_eq!(depth, expected);
        assert_eq!(store.read_count() - before, 1);
    }
    assert_eq!(
        store
            .thread_with_agent_depth(&ThreadId::new(), 3)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn waiting_by_task_or_child_keeps_repetitions_and_missing_positions() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let app = store.create_project(project("/work/app")).await.unwrap();
    let parent = store.create_thread(thread(&app.id)).await.unwrap();
    let child = spawn_bench_agent(&store, &parent.id, &app.id).await;
    let second = spawn_bench_agent(&store, &parent.id, &app.id).await;
    let children = store
        .parent_agents_snapshot(&parent.id)
        .await
        .unwrap()
        .local;
    let first_task = &children[0].item;
    let second_task = &children[1].item;
    let ids = [
        second_task.id.to_string(),
        child.to_string(),
        "missing".to_owned(),
        first_task.id.to_string(),
        parent.id.to_string(),
        second.to_string(),
        child.to_string(),
        second_task.id.to_string(),
    ];
    let found = store.lookup_agent_items(&ids).await.unwrap();
    for (id, expected) in ids.iter().zip(&found) {
        let before = store.read_count();
        let single = store.lookup_agent_item(id).await.unwrap();
        assert_eq!(&single, expected);
        assert_eq!(store.read_count() - before, 1);
    }
    assert_eq!(
        found.iter().map(Option::as_ref).collect::<Vec<_>>(),
        [
            Some(second_task),
            Some(first_task),
            None,
            Some(first_task),
            None,
            Some(second_task),
            Some(first_task),
            Some(second_task)
        ]
    );
    assert_eq!(
        store.lookup_agent_items(&ids[..2]).await.unwrap(),
        &found[..2]
    );
}

#[tokio::test]
async fn a_wait_keeps_the_task_or_child_when_the_other_disappears() {
    use forge_store::{AgentSnapshot, AgentSnapshotTarget};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let app = store.create_project(project("/work/app")).await.unwrap();
    let parent = store.create_thread(thread(&app.id)).await.unwrap();
    let child = spawn_bench_agent(&store, &parent.id, &app.id).await;
    let worker = store.thread(&child).await.unwrap().unwrap();
    let task = worker.spawned_by.clone().unwrap();
    let item = store.item(&task).await.unwrap().unwrap();
    let targets = vec![
        AgentSnapshotTarget::Local {
            item_id: artisan_api::ItemId::new(),
            child: child.clone(),
        },
        AgentSnapshotTarget::Local {
            item_id: task.clone(),
            child: ThreadId::new(),
        },
        AgentSnapshotTarget::Local {
            item_id: task,
            child,
        },
    ];
    let snapshots = store.agent_snapshots(targets).await.unwrap();
    let [
        AgentSnapshot::Local(first),
        AgentSnapshot::Local(second),
        AgentSnapshot::Local(both),
    ] = snapshots.as_slice()
    else {
        panic!("the three local waits keep their positions");
    };
    assert!(first.item.is_none());
    assert_eq!(first.thread.as_ref(), Some(&worker));
    assert_eq!(
        first.state.activity,
        forge_store::ChildActivity::RunnableInput
    );
    assert_eq!(second.item.as_ref(), Some(&item));
    assert!(second.thread.is_none());
    assert_eq!(second.state.activity, forge_store::ChildActivity::Cancelled);
    assert_eq!(both.item.as_ref(), Some(&item));
    assert_eq!(both.thread.as_ref(), Some(&worker));
}

#[tokio::test]
async fn a_child_question_takes_priority_over_queued_input_until_answered() {
    use artisan_api::{ItemId, ItemKind, Phase, Status};
    use forge_store::{AgentSnapshot, AgentSnapshotTarget, ChildActivity, NewItem};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let app = store.create_project(project("/work/app")).await.unwrap();
    let parent = store.create_thread(thread(&app.id)).await.unwrap();
    let child = spawn_bench_agent(&store, &parent.id, &app.id).await;
    spawn_bench_agent(&store, &parent.id, &app.id).await;
    let id = ItemId::new();
    store
        .upsert_item(NewItem {
            id: id.clone(),
            thread_id: child.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::AwaitingUser,
            kind: ItemKind::AssistantMessage {
                text: "Continue?".into(),
                phase: Phase::Final,
            },
        })
        .await
        .unwrap();

    for expected in [ChildActivity::WaitingForUser, ChildActivity::RunnableInput] {
        let listed = store.parent_agents_snapshot(&parent.id).await.unwrap();
        assert_eq!(listed.local[0].state.activity, expected);
        assert_eq!(listed.local[1].state.activity, ChildActivity::RunnableInput);
        let watched = store
            .agent_snapshots(vec![AgentSnapshotTarget::Local {
                item_id: ItemId::new(),
                child: child.clone(),
            }])
            .await
            .unwrap();
        let [AgentSnapshot::Local(agent)] = watched.as_slice() else {
            panic!("expected the child to remain visible without its task");
        };
        assert_eq!(agent.state.activity, expected);
        if expected == ChildActivity::WaitingForUser {
            store
                .set_item_status(id.clone(), Status::Done)
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn a_project_lists_its_own_delegated_tasks_alongside_local_agents() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let home = ProjectId::scratch();
    let app = ProjectId::new();
    for id in [&home, &app] {
        store
            .create_project(CreateProject {
                id: id.clone(),
                path: format!("/work/{id}"),
                name: None,
            })
            .await
            .unwrap();
        store
            .create_thread(CreateThread {
                id: id.conversation(),
                ..thread(id)
            })
            .await
            .unwrap();
    }
    let chat = app.conversation();
    let personal = home.conversation();
    let local = spawn_bench_agent(&store, &chat, &app).await;
    let delegated = spawn_bench_agent(&store, &personal, &app).await;
    let other = store.create_project(project("/work/other")).await.unwrap();
    spawn_bench_agent(&store, &personal, &other.id).await;

    let snapshot = store.parent_agents_snapshot(&chat).await.unwrap();
    let [first, second] = snapshot.local.as_slice() else {
        panic!("expected only the project's local and delegated workers");
    };
    assert_eq!(first.thread.id, local);
    assert_eq!(second.thread.id, delegated);
    let task = store
        .item(second.thread.spawned_by.as_ref().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.item, task);
    assert_eq!(task.thread_id, personal);
    assert_eq!(
        store.daemon_workers(&chat).await.unwrap(),
        [task, first.item.clone()]
    );
}

#[tokio::test]
async fn agent_threads_and_agent_tree_use_parent_agent_index() {
    let dir = tempfile::tempdir().unwrap();
    let _store = Store::open(dir.path()).unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();

    for (name, query) in [
        (
            "agent_threads",
            include_str!("../src/sql/state/agent_threads.sql"),
        ),
        (
            "agent_tree",
            include_str!("../src/sql/state/agent_tree.sql"),
        ),
    ] {
        let plan = explain_plan(&conn, query);
        assert!(
            plan.iter()
                .any(|step| step.contains("SEARCH threads USING INDEX threads_parent_agent")),
            "{name} should use the parent index, got {plan:?}"
        );
        assert!(
            !plan.iter().any(|step| step.contains("SCAN threads")),
            "{name} scanned threads: {plan:?}"
        );
    }
}

#[tokio::test]
async fn agent_threads_and_agent_tree_stay_flat_at_500_2000_and_5000_threads() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store.create_project(project("/work/bench")).await.unwrap();
    let root = store.create_thread(thread(&project.id)).await.unwrap();

    let mut children = Vec::new();
    for _ in 0..3 {
        children.push(spawn_bench_agent(&store, &root.id, &project.id).await);
    }
    for (index, child) in children.iter().enumerate() {
        let count = if index == 0 { 3 } else { 2 };
        for _ in 0..count {
            spawn_bench_agent(&store, child, &project.id).await;
        }
    }

    let conn = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mut inserted = 11usize;
    for target in [500usize, 2_000, 5_000] {
        let tx = conn.unchecked_transaction().unwrap();
        {
            let mut stmt = tx
                .prepare("INSERT INTO threads (id, seq, body) VALUES (?1, ?2, ?3)")
                .unwrap();
            while inserted < target {
                inserted += 1;
                let id = format!("noise-thread-{inserted}");
                let seq = i64::try_from(inserted + 1000).unwrap();
                let body = serde_json::json!({
                    "id": id,
                    "project_id": project.id.as_str(),
                    "config": EngineConfig::new(EngineId::Claude),
                    "title": format!("Noise {inserted}"),
                    "seq": seq,
                    "activity_seq": seq,
                    "settled_seq": 0,
                    "created_at": 1_700_000_000_000_i64,
                    "updated_at": 1_700_000_000_000_i64,
                })
                .to_string();
                stmt.execute(rusqlite::params![id, seq, body]).unwrap();
            }
        }
        tx.commit().unwrap();

        let runs = 20u32;
        let t0 = std::time::Instant::now();
        for _ in 0..runs {
            let direct = store.agent_threads(&root.id).await.unwrap();
            assert_eq!(direct.len(), 3);
        }
        let single_ms = t0.elapsed().as_secs_f64() * 1000.0 / f64::from(runs);
        assert!(
            single_ms < 20.0,
            "agent_threads at {target} threads should stay flat, got {single_ms:.3}ms"
        );

        let t1 = std::time::Instant::now();
        for _ in 0..runs {
            let tree = store.agent_tree(&root.id).await.unwrap();
            assert_eq!(tree.len(), 11);
        }
        let tree_ms = t1.elapsed().as_secs_f64() * 1000.0 / f64::from(runs);
        assert!(
            tree_ms < 20.0,
            "11-node agent_tree at {target} threads should stay flat well below 89.3ms baseline, got {tree_ms:.3}ms"
        );
    }
}

#[tokio::test]
async fn resuming_a_workspace_skips_unchanged_threads_and_rejects_a_future_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let first = store.create_project(project("/work/first")).await.unwrap();
    let shown = store.create_thread(thread(&first.id)).await.unwrap();
    let before = store.state_compact().await.unwrap();
    let second = store.create_project(project("/work/second")).await.unwrap();
    let (metadata, cursor) = store.resume_state(before.head).await.unwrap();
    assert_eq!(cursor, Some(before.head));
    assert!(metadata.threads.is_empty() && metadata.projects.is_empty());
    assert!(
        store
            .transcript_unchanged(&shown.id, before.head)
            .await
            .unwrap()
    );
    let events = store
        .changes_since_scoped(before.head, 10, true, Some(shown.id.clone()))
        .await
        .unwrap()
        .unwrap();
    assert!(events.iter().any(|change| matches!(&change.event,
        artisan_api::Event::Project { project } if project.id == second.id)));
    store
        .upsert_item(forge_store::NewItem {
            id: artisan_api::ItemId::new(),
            thread_id: shown.id.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: artisan_api::Status::Done,
            kind: artisan_api::ItemKind::AssistantMessage {
                text: "Hello".into(),
                phase: artisan_api::Phase::Final,
            },
        })
        .await
        .unwrap();
    let after_message = store.head();
    assert!(
        !store
            .transcript_unchanged(&shown.id, before.head)
            .await
            .unwrap()
    );
    store
        .update_thread(
            &shown.id,
            UpdateThread {
                title: Some("A new title".into()),
                ..UpdateThread::default()
            },
        )
        .await
        .unwrap();
    assert!(
        store
            .transcript_unchanged(&shown.id, after_message)
            .await
            .unwrap(),
        "a title is not part of the transcript"
    );
    assert!(
        !store
            .transcript_unchanged(&ThreadId::new(), after_message)
            .await
            .unwrap()
    );
    let future = store.head() + 1;
    assert!(!store.transcript_unchanged(&shown.id, future).await.unwrap());
    assert!(
        !store
            .transcript_unchanged(&shown.id, u64::MAX)
            .await
            .unwrap()
    );
    assert!(
        store
            .changes_since_scoped(future, 10, true, None)
            .await
            .unwrap()
            .is_none()
    );
    let (recovered, cursor) = store.resume_state(future).await.unwrap();
    assert_eq!(cursor, None);
    assert_eq!(recovered.threads[0].id, shown.id);
}

#[tokio::test]
async fn a_refused_last_project_update_rolls_back_the_editor_thread() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let project = store.create_project(project("/work")).await.unwrap();
    let create = thread(&project.id);
    let id = create.id.clone();
    let db = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    db.execute_batch(include_str!("threads/refuse_last_project.sql"))
        .unwrap();
    assert!(matches!(
        store.create_editor_thread(create).await,
        Err(CreateThreadError::LastProject { .. })
    ));
    assert!(store.thread(&id).await.unwrap().is_none());
    assert!(
        store
            .setting(artisan_api::LAST_PROJECT_KEY)
            .await
            .unwrap()
            .is_none()
    );
}
