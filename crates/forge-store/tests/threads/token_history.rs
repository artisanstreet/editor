use super::*;
use artisan_api::{EngineConfig, EngineId, RunOutcome, RunState, Seat, Usage};

#[tokio::test]
async fn token_history_counts_the_latest_totals_once_and_keeps_the_original_account() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in(dir.path(), crate::Environment::system()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/usage".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            title: None,
            config: EngineConfig::new(EngineId::Codex),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let now = store.now();
    let mut run = Run {
        config: None,
        id: RunId::new(),
        thread_id: thread.id,
        engine: EngineId::Codex,
        model: Some("model".into()),
        input_cutoff: thread.activity_seq,
        state: RunState::Running,
        usage: Usage::default(),
        session_id: None,
        seq: 0,
        started_at: now - 400 * 86_400_000,
        continuation: None,
        seat: Seat::Primary,
    };
    run = store
        .begin_run_for_account(run, Some("one@example.com".into()))
        .await
        .unwrap();
    assert_eq!(
        store.token_history().await.unwrap(),
        <[artisan_api::TokenBucket; 0]>::default()
    );
    run.usage.input = 55;
    run = store.upsert_run(run).await.unwrap();
    assert_eq!(store.token_history().await.unwrap()[0].input, 55);
    run.usage.input = 71;
    run.usage.cache_read = 100;
    run.usage.cost_usd = Some(0.125);
    run.finish(RunOutcome::Done, None, now).unwrap();
    store.upsert_run(run.clone()).await.unwrap();
    run.id = RunId::new();
    run.started_at += 3_600_000;
    run.seat = Seat::Pooled {
        account: artisan_api::AccountId::new("other".into()),
    };
    store.upsert_run(run).await.unwrap();
    let rows = store.token_history().await.unwrap();
    assert_eq!(rows.len(), 2);
    let named = rows
        .iter()
        .find(|row| row.account.as_deref() == Some("one@example.com"))
        .unwrap();
    assert_eq!(
        (named.input, named.cached, named.runs, named.priced),
        (71, 100, 1, 1)
    );
    assert_eq!(named.threads_started, 1);
    assert_eq!(named.cost_usd, Some(0.125));
    let pooled = rows.iter().find(|row| row.account.is_none()).unwrap();
    assert_eq!(pooled.threads_started, 0);
    assert_eq!(pooled.pooled.as_ref().unwrap().as_str(), "other");
}
