use super::*;
use artisan_account::MachineCredential;
use artisan_api::{
    Collection, CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, ProjectId,
    Run, RunId, RunOutcome, RunState, Seat, Status, Usage,
};
use axum::{Json, Router, http::HeaderMap, routing::post};
use forge_store::{NewItem, Settlement};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use test_support::http::StubServer;
use tokio::sync::broadcast::error::TryRecvError;

async fn create_thread(store: &Store) -> ThreadId {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/private/workspace".into(),
            name: None,
        })
        .await
        .unwrap();
    store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            title: Some("Private title".into()),
            config: EngineConfig::new(EngineId::Claude),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id
}

fn question(thread: &ThreadId) -> NewItem {
    NewItem {
        id: ItemId::new(),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status: Status::AwaitingUser,
        kind: ItemKind::Question {
            blocking: true,
            questions: Collection::Inline(Vec::new()),
            answers: None,
            answer_text: None,
        },
    }
}

async fn settle(store: &Store, thread: &ThreadId, outcome: RunOutcome) {
    let mut run = store
        .upsert_run(Run {
            id: RunId::new(),
            config: None,
            thread_id: thread.clone(),
            engine: EngineId::Claude,
            model: None,
            input_cutoff: 0,
            state: RunState::Running,
            usage: Usage::default(),
            session_id: Some("private session".into()),
            seq: 0,
            started_at: 1,
            continuation: None,
            seat: Seat::Primary,
        })
        .await
        .unwrap();
    run.state = RunState::Finished {
        outcome,
        error: None,
        ended_at: 2,
    };
    store
        .settle_run(Settlement {
            run,
            open: Vec::new(),
            attempted: Vec::new(),
            park: None,
            note: None,
            background_work: false,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn notify_once_for_a_new_question_and_skip_it_if_answered_during_discovery() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::open(data.path()).unwrap();
    let thread = create_thread(&store).await;
    let mut changes = store.subscribe_attention();
    let mut item = question(&thread);
    store.upsert_item(item.clone()).await.unwrap();
    let change = changes.try_recv().unwrap();
    assert_eq!(
        current(&store, &change).await.unwrap(),
        Some(Kind::Question)
    );
    item.kind = ItemKind::Question {
        blocking: false,
        questions: Collection::Inline(Vec::new()),
        answers: None,
        answer_text: None,
    };
    store.upsert_item(item.clone()).await.unwrap();
    assert_eq!(changes.try_recv(), Err(TryRecvError::Empty));
    item.status = Status::Done;
    let answering = store.clone();
    let server = StubServer::serve(Router::new().route(
        "/v1/editor/push/status",
        post(move || async move {
            answering.upsert_item(item).await.unwrap();
            Json(json!({"enabled":true}))
        }),
    ))
    .await;
    let client = CoreMachineClient::new(
        server.url(),
        MachineCredential::new("owner".into(), "computer".into(), [1; 32]),
    )
    .unwrap();
    let before = store.read_count();
    notify(&store, &client, &change).await.unwrap();
    assert_eq!(store.read_count() - before, 2);
    assert_eq!(current(&store, &change).await.unwrap(), None);
    assert_eq!(changes.try_recv(), Err(TryRecvError::Empty));
}

#[tokio::test]
async fn a_waiting_question_only_notifies_its_own_thread_in_an_active_project() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::open(data.path()).unwrap();
    let thread = create_thread(&store).await;
    let other = create_thread(&store).await;
    let project = store.thread(&thread).await.unwrap().unwrap().project_id;
    let mut changes = store.subscribe_attention();
    let item = question(&thread);
    let mismatched = Attention::Question {
        thread: other,
        item: item.id.clone(),
    };
    store.upsert_item(item).await.unwrap();
    let change = changes.try_recv().unwrap();
    assert_eq!(current(&store, &mismatched).await.unwrap(), None);
    assert_eq!(
        current(&store, &change).await.unwrap(),
        Some(Kind::Question)
    );
    store.remove_project(&project).await.unwrap();
    assert_eq!(current(&store, &change).await.unwrap(), None);
}

#[tokio::test]
async fn a_question_or_project_removal_suppresses_an_earlier_completion() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::open(data.path()).unwrap();
    let thread = create_thread(&store).await;
    let project = store.thread(&thread).await.unwrap().unwrap().project_id;
    let mut changes = store.subscribe_attention();
    settle(&store, &thread, RunOutcome::Done).await;
    let result = changes.try_recv().unwrap();
    assert_eq!(
        current(&store, &result).await.unwrap(),
        Some(Kind::Finished)
    );
    let mut item = question(&thread);
    store.upsert_item(item.clone()).await.unwrap();
    assert_eq!(current(&store, &result).await.unwrap(), None);
    item.status = Status::Done;
    store.upsert_item(item).await.unwrap();
    assert_eq!(
        current(&store, &result).await.unwrap(),
        Some(Kind::Finished)
    );
    store.remove_project(&project).await.unwrap();
    assert_eq!(current(&store, &result).await.unwrap(), None);
}

async fn registered_device() -> (StubServer, CoreMachineClient, Arc<Mutex<Vec<Value>>>) {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&sent);
    let server = StubServer::serve(
        Router::new()
            .route(
                "/v1/editor/push/status",
                post(|Json(body): Json<Value>| async move {
                    assert_eq!(body, json!({}));
                    Json(json!({"enabled":true}))
                }),
            )
            .route(
                "/v1/editor/push/notify",
                post(
                    move |headers: HeaderMap, Json(body): Json<Value>| async move {
                        assert_eq!(headers["x-ast-machine"], "computer");
                        assert!(
                            headers["authorization"]
                                .to_str()
                                .unwrap()
                                .starts_with("AST-Machine ")
                        );
                        requests.lock().unwrap().push(body);
                        Json(json!({"accepted":true}))
                    },
                ),
            ),
    )
    .await;
    let credentials = MachineCredential::new("owner".into(), "computer".into(), [2; 32]);
    let client = CoreMachineClient::new(server.url(), credentials).unwrap();
    (server, client, sent)
}

#[tokio::test]
async fn a_question_on_a_draining_store_reaches_the_device_once_during_handover() {
    let data = tempfile::tempdir().unwrap();
    let draining = Store::open(data.path()).unwrap();
    let thread = create_thread(&draining).await;
    let active = Store::join(data.path()).unwrap();
    let (_server, client, sent) = registered_device().await;
    let tasks = tokio_util::task::TaskTracker::new();
    let stop = CancellationToken::new();
    start(&draining, client.clone(), &stop, &tasks);
    start(&active, client, &stop, &tasks);
    draining.upsert_item(question(&thread)).await.unwrap();
    test_support::wait::eventually(
        "a device notification from the draining writer",
        Duration::from_secs(15),
        || async { !sent.lock().unwrap().is_empty() },
    )
    .await;
    stop.cancel();
    tasks.close();
    test_support::wait::within(
        "notification delivery to stop",
        Duration::from_secs(5),
        tasks.wait(),
    )
    .await;
    assert_eq!(
        *sent.lock().unwrap(),
        [json!({"kind":"Question","thread":thread})]
    );
}

#[tokio::test]
async fn only_the_latest_unattended_result_reaches_a_registered_device() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::open(data.path()).unwrap();
    let thread = create_thread(&store).await;
    let mut changes = store.subscribe_attention();
    settle(&store, &thread, RunOutcome::Cancelled).await;
    assert_eq!(changes.try_recv(), Err(TryRecvError::Empty));
    settle(&store, &thread, RunOutcome::Failed).await;
    let previous = changes.try_recv().unwrap();
    assert_eq!(
        current(&store, &previous).await.unwrap(),
        Some(Kind::Failed)
    );
    settle(&store, &thread, RunOutcome::Done).await;
    let latest = changes.try_recv().unwrap();
    assert_eq!(current(&store, &previous).await.unwrap(), None);
    let (_server, client, sent) = registered_device().await;
    notify(&store, &client, &previous).await.unwrap();
    let before = store.read_count();
    notify(&store, &client, &latest).await.unwrap();
    assert_eq!(store.read_count() - before, 2);
    assert_eq!(
        *sent.lock().unwrap(),
        [json!({"kind":"Finished","thread":thread})]
    );
}

#[tokio::test]
async fn a_computer_checks_for_devices_before_disclosing_a_thread_identifier() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::open(data.path()).unwrap();
    let thread = create_thread(&store).await;
    let mut changes = store.subscribe_attention();
    store.upsert_item(question(&thread)).await.unwrap();
    let change = changes.try_recv().unwrap();
    let server = StubServer::serve(Router::new().route(
        "/v1/editor/push/status",
        post(|| async { Json(json!({"enabled":false})) }),
    ))
    .await;
    let client = CoreMachineClient::new(
        server.url(),
        MachineCredential::new("owner".into(), "computer".into(), [2; 32]),
    )
    .unwrap();
    notify(&store, &client, &change).await.unwrap();
}

#[tokio::test]
async fn a_phone_hears_from_the_assistant_only_when_its_project_is_audible() {
    use artisan_api::daemon::{DAY, ENABLED, HOUR, PROFILE};
    let data = tempfile::tempdir().unwrap();
    let store = Store::open(data.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/private/workspace".into(),
            name: None,
        })
        .await
        .unwrap()
        .id;
    let thread = store
        .create_thread(CreateThread {
            id: project.conversation(),
            project_id: project.clone(),
            title: None,
            config: EngineConfig::new(EngineId::Claude),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id;
    let mut changes = store.subscribe_attention();
    settle(&store, &thread, RunOutcome::Done).await;
    let finished = changes.try_recv().unwrap();
    store.upsert_item(question(&thread)).await.unwrap();
    let asked = changes.try_recv().unwrap();
    assert_eq!(current(&store, &asked).await.unwrap(), None);
    store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    assert_eq!(current(&store, &asked).await.unwrap(), Some(Kind::Question));
    let mut answered = question(&thread);
    let Attention::Question { item, .. } = asked else {
        panic!("a question asks for attention");
    };
    answered.id = item;
    answered.status = Status::Done;
    store.upsert_item(answered).await.unwrap();
    let active = store.thread(&thread).await.unwrap().unwrap().activity_at;
    let hour = active.rem_euclid(DAY) / HOUR;
    let quiet = json!({"start_utc": hour, "end_utc": (hour + 1) % 24});
    for (profile, expected) in [
        (json!({}), Some(Kind::Finished)),
        (json!({"quiet": quiet}), None),
        (json!({"notifications": false}), None),
    ] {
        store
            .set_setting(PROFILE.into(), profile.clone())
            .await
            .unwrap();
        assert_eq!(
            current(&store, &finished).await.unwrap(),
            expected,
            "{profile}"
        );
    }
}
