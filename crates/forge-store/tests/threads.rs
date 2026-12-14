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
    let mut seen: HashSet<ThreadId> = state
        .threads
        .iter()
        .map(|thread| thread.id.clone())
        .collect();
    assert!(
        seen.len() < created.len(),
        "some threads are left for paging"
    );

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
        seen.extend(page.threads.iter().map(|thread| thread.id.clone()));
        let Some(next) = page.next else { break };
        cursor = next;
    }
    assert_eq!(
        seen, created,
        "paging on from the state reaches every thread"
    );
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
        first.get_or_insert(made.id);
    }
    let error = store
        .create_project(project("/work/extra"))
        .await
        .unwrap_err();
    assert!(
        matches!(*error.cause, CreateProjectFailure::TooMany { .. }),
        "{error:?}"
    );
    store.remove_project(&first.unwrap()).await.unwrap();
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

    let state = store.state_compact().await.unwrap();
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
