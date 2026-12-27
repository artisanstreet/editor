use crate::generation::{PeerReads, publish_peer_commits};
use crate::{ServeConfig, start_generation_with_harness};
use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, Phase, ProjectId,
    RunStatus, SendMessage, Status, ThreadId,
};
use forge_engines::{EngineEvent, Harness, Input, LiveKind, Outcome, RunIo, Turn};
use forge_runs::{
    ErrorClass, Hub,
    runtime::{self, Command, Registry},
};
use forge_store::Store;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

struct Script {
    name: &'static str,
    starts: Arc<AtomicUsize>,
    release: Arc<Notify>,
}
impl Harness for Script {
    fn run(&self, turn: Turn, mut io: RunIo) -> futures::future::BoxFuture<'static, Outcome> {
        let name = self.name;
        let starts = Arc::clone(&self.starts);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            starts.fetch_add(1, Ordering::SeqCst);
            io.emit(EngineEvent::Session {
                id: format!("{name}-session"),
            })
            .await;
            io.emit(EngineEvent::InputAccepted { id: turn.input.id })
                .await;
            if turn.input.text == "linger" {
                io.cancel.cancelled().await;
                release.notified().await;
                return Outcome::cancelled();
            }
            if turn.input.text == "hold" {
                io.emit(EngineEvent::Item {
                    key: "question".into(),
                    parent: None,
                    status: Status::AwaitingUser,
                    kind: ItemKind::Question {
                        blocking: true,
                        questions: vec![artisan_api::Question {
                            id: "ready".into(),
                            header: None,
                            text: "Continue?".into(),
                            multi_select: false,
                            options: vec![artisan_api::QuestionOption {
                                id: "yes".into(),
                                label: "Yes".into(),
                                description: None,
                            }]
                            .into(),
                        }]
                        .into(),
                        answers: None,
                        answer_text: None,
                    },
                })
                .await;
                loop {
                    tokio::select! {
                        ()=io.cancel.cancelled()=>return Outcome::cancelled(),
                        input=io.inbox.recv()=>match input {
                            Some(Input::Steer(input)) if input.text == "unheard" => {}
                            Some(Input::Steer(input))=>{
                                io.emit(EngineEvent::InputAccepted {id:input.id}).await;
                                io.emit(EngineEvent::Live {target:LiveKind::Reasoning,text:format!("{name}:{}",input.text),append:false}).await;
                            }
                            Some(Input::Answer {key,answer})=>{
                                assert_eq!(key,"question");
                                assert!(matches!(answer,artisan_api::Answer::Question {..}));
                                io.emit(EngineEvent::Status {key,status:Status::Done}).await;
                                io.emit(EngineEvent::Live {target:LiveKind::Reasoning,text:format!("{name}:answered"),append:false}).await;
                            }
                            Some(Input::ClearGoal|Input::SetPermissions(_)|Input::InterruptSteer(_))=>{}
                            None=>return Outcome::failed("inbox closed during handoff"),
                        }
                    }
                }
            }
            io.emit(EngineEvent::Item {
                key: "result".into(),
                parent: None,
                status: Status::Done,
                kind: ItemKind::AssistantMessage {
                    text: format!("{name}:{}", turn.input.text).into(),
                    phase: Phase::Final,
                },
            })
            .await;
            Outcome::done()
        })
    }
}

fn message(text: &str) -> SendMessage {
    SendMessage {
        id: ItemId::new(),
        text: text.into(),
        images: vec![],
        config: None,
        draft: None,
        steer: artisan_api::Steer::Queue,
    }
}

async fn wait(store: &Store, thread: &ThreadId, status: RunStatus) {
    test_support::wait::eventually(
        "the thread's latest run",
        Duration::from_secs(10),
        || async {
            store
                .latest_run(thread)
                .await
                .unwrap()
                .is_some_and(|run| run.status() == status)
        },
    )
    .await;
}

async fn generation(
    data: &std::path::Path,
    registry: &Registry,
    name: &'static str,
    starts: Arc<AtomicUsize>,
    release: Arc<Notify>,
) -> (Hub, std::net::SocketAddr) {
    let harness: Arc<dyn Harness> = Arc::new(Script {
        name,
        starts,
        release,
    });
    let server = start_generation_with_harness(
        ServeConfig {
            data_dir: data.to_path_buf(),
            listen: "127.0.0.1:0".parse().unwrap(),
        },
        registry.clone(),
        "127.0.0.1:47900".parse().unwrap(),
        Arc::new(move |_| Arc::clone(&harness)),
    )
    .await
    .unwrap();
    let hub = server.hub().clone();
    let backend = server.local_addr().unwrap();
    tokio::spawn(server.run());
    (hub, gateway(backend))
}

#[cfg(unix)]
fn gateway(backend: std::net::SocketAddr) -> std::net::SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let gateway = tokio::net::TcpListener::from_std(listener).unwrap();
    tokio::spawn(async move {
        loop {
            let (client, peer) = gateway.accept().await.unwrap();
            tokio::spawn(crate::forwarded::forward(client, peer, backend));
        }
    });
    address
}

#[cfg(not(unix))]
const fn gateway(backend: std::net::SocketAddr) -> std::net::SocketAddr {
    backend
}

async fn generation_threads(data: &std::path::Path, count: usize) -> (Store, Vec<ThreadId>) {
    let store = Store::open(data).unwrap();
    let binary = data
        .join("engines/claude/versions/1.0.0")
        .join(forge_engines::host_entry(EngineId::Claude).unwrap());
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(binary, "").unwrap();
    std::fs::write(data.join("engines/claude/current"), "1.0.0").unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: data.display().to_string(),
            name: None,
        })
        .await
        .unwrap();
    let mut threads = Vec::with_capacity(count);
    for _ in 0..count {
        threads.push(
            store
                .create_thread(CreateThread {
                    id: ThreadId::new(),
                    project_id: project.id.clone(),
                    config: EngineConfig::new(EngineId::Claude),
                    title: None,
                    parent_thread_id: None,
                    spawned_by: None,
                })
                .await
                .unwrap()
                .id,
        );
    }
    (store, threads)
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario preserves an original run across promotion, steering, answering, cancellation and retirement"
)]
async fn new_turns_use_the_replacement_while_old_turns_keep_their_identity_and_control_channels() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    let (store, threads) = generation_threads(data, 2).await;
    let registry = Registry::open(data).unwrap();
    let old_starts = Arc::new(AtomicUsize::new(0));
    let new_starts = Arc::new(AtomicUsize::new(0));
    let (old, _) = generation(
        data,
        &registry,
        "old",
        Arc::clone(&old_starts),
        Arc::default(),
    )
    .await;
    let old_member = old.generation().unwrap().member().clone();
    runtime::request(&old_member, &Command::Activate)
        .await
        .unwrap();
    registry.promote(&old_member).unwrap();
    old.send_message(&threads[0], message("hold"))
        .await
        .unwrap();
    wait(&store, &threads[0], RunStatus::Running).await;
    let original = store.latest_run(&threads[0]).await.unwrap().unwrap();
    let (replacement, _) = generation(
        data,
        &registry,
        "new",
        Arc::clone(&new_starts),
        Arc::default(),
    )
    .await;
    let new_member = replacement.generation().unwrap().member().clone();
    let mut events = replacement.store().subscribe();
    assert_eq!(
        store.latest_run(&threads[0]).await.unwrap().unwrap().id,
        original.id
    );
    runtime::request(&new_member, &Command::Activate)
        .await
        .unwrap();
    registry.promote(&new_member).unwrap();
    runtime::request(&old_member, &Command::Drain)
        .await
        .unwrap();
    old.send_message(&threads[1], message("fresh"))
        .await
        .unwrap();
    wait(&store, &threads[1], RunStatus::Done).await;
    assert_eq!(
        store.last_reply(&threads[1]).await.unwrap().unwrap(),
        "new:fresh"
    );
    assert_eq!(new_starts.load(Ordering::SeqCst), 1);
    assert_eq!(old_starts.load(Ordering::SeqCst), 1);
    assert_eq!(
        runtime::request(&old_member, &Command::Retire)
            .await
            .unwrap(),
        false
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(
            events.recv().await.unwrap().event,
            artisan_api::Event::Reset
        ) {}
    })
    .await
    .unwrap();
    replacement
        .send_message(&threads[0], message("steered"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10),async {loop {if matches!(&events.recv().await.unwrap().event,artisan_api::Event::Live {text,..} if text=="old:steered") {break;}}}).await.unwrap();
    let question = awaiting_question(&store).await;
    replacement
        .answer(
            &question.id,
            artisan_api::Answer::Question {
                answers: vec![Some(artisan_api::QuestionAnswer::Choices {
                    ids: vec!["yes".into()].into(),
                })],
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10),async {loop {if matches!(&events.recv().await.unwrap().event,artisan_api::Event::Live {text,..} if text=="old:answered") {break;}}}).await.unwrap();
    assert_eq!(
        store.latest_run(&threads[0]).await.unwrap().unwrap().id,
        original.id
    );
    replacement.cancel(&threads[0]).await.unwrap();
    wait(&store, &threads[0], RunStatus::Cancelled).await;
    test_support::wait::eventually(
        "the old generation to let go of its threads",
        Duration::from_secs(10),
        || async { old.local_active_count() == 0 },
    )
    .await;
    assert_eq!(
        runtime::request(&old_member, &Command::Retire)
            .await
            .unwrap(),
        true
    );
    runtime::request(&new_member, &Command::Stop).await.unwrap();
}

struct Overlap {
    directory: tempfile::TempDir,
    store: Store,
    threads: Vec<ThreadId>,
    old: Hub,
    new: Hub,
    new_address: std::net::SocketAddr,
    new_member: runtime::Member,
    new_starts: Arc<AtomicUsize>,
    release: Arc<Notify>,
}

async fn overlap(held: &[&str]) -> Overlap {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    let (store, threads) = generation_threads(data, 3).await;
    let registry = Registry::open(data).unwrap();
    let release = Arc::new(Notify::new());
    let (old, _) = generation(
        data,
        &registry,
        "old",
        Arc::new(AtomicUsize::new(0)),
        Arc::clone(&release),
    )
    .await;
    let old_member = old.generation().unwrap().member().clone();
    runtime::request(&old_member, &Command::Activate)
        .await
        .unwrap();
    registry.promote(&old_member).unwrap();
    for (thread, text) in threads.iter().zip(held) {
        old.send_message(thread, message(text)).await.unwrap();
        wait(&store, thread, RunStatus::Running).await;
    }
    let new_starts = Arc::new(AtomicUsize::new(0));
    let (new, new_address) = generation(
        data,
        &registry,
        "new",
        Arc::clone(&new_starts),
        Arc::default(),
    )
    .await;
    let new_member = new.generation().unwrap().member().clone();
    runtime::request(&new_member, &Command::Activate)
        .await
        .unwrap();
    registry.promote(&new_member).unwrap();
    Overlap {
        directory,
        store,
        threads,
        old,
        new,
        new_address,
        new_member,
        new_starts,
        release,
    }
}

async fn awaiting_question(store: &Store) -> artisan_api::PendingItem {
    test_support::wait::eventually("a question", Duration::from_secs(10), || async {
        !store.items_awaiting_user().await.unwrap().is_empty()
    })
    .await;
    store.items_awaiting_user().await.unwrap().remove(0)
}

async fn overlapping(hub: &Hub) {
    test_support::wait::eventually(
        "the generations to overlap",
        Duration::from_secs(10),
        || async { hub.generation().unwrap().overlapping() },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_the_owning_generation_refuses_reaches_the_editor_as_a_conflict() {
    let overlap = overlap(&["hold"]).await;
    let question = awaiting_question(&overlap.store).await;
    overlapping(&overlap.new).await;
    let approval = artisan_api::Answer::Approval {
        decision: artisan_api::Decision::AllowOnce,
    };
    let refused = overlap
        .new
        .answer(&question.id, approval.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(refused, forge_runs::AnswerError::Peer { .. }),
        "{}",
        diagnostics::chain(&refused)
    );
    assert_eq!(refused.class(), ErrorClass::Conflict);
    let editor = crate::tests::paired(&overlap.store, overlap.new_address, "routed answer").await;
    let response = editor
        .http()
        .post(editor.url(&format!("/items/{}/answer", question.id)))
        .json(&approval)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    let body: artisan_api::ApiError = response.json().await.unwrap();
    assert_eq!(
        body.failure,
        artisan_api::Failure::Run(artisan_api::RunFailure::AnswerRefused {
            item: Some(question.id.clone()),
            reason: artisan_api::AnswerRefusal::NotAnApproval,
        })
    );
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_editor_reply_that_cannot_reach_the_other_generation_fails_instead_of_expiring() {
    let overlap = overlap(&["hold"]).await;
    overlapping(&overlap.new).await;
    let editor = crate::tests::paired(&overlap.store, overlap.new_address, "editor reply").await;
    let reply = artisan_api::EditorReply::Ok(serde_json::json!(null));
    let unknown = editor
        .http()
        .post(editor.url("/editor/calls/no-such-call"))
        .json(&reply)
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), 410);
    let old = overlap.old.generation().unwrap().member().id.clone();
    std::fs::write(
        overlap
            .directory
            .path()
            .join("runtime/generations")
            .join(format!("{old}.json")),
        "not a generation",
    )
    .unwrap();
    let unreachable = editor
        .http()
        .post(editor.url("/editor/calls/no-such-call"))
        .json(&reply)
        .send()
        .await
        .unwrap();
    assert_eq!(unreachable.status(), 500);
    let error: artisan_api::ApiError = unreachable.json().await.unwrap();
    assert_eq!(error.code, artisan_api::ErrorCode::Internal);
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_the_old_generation_has_not_taken_does_not_hold_up_other_threads() {
    let overlap = overlap(&["hold"]).await;
    overlap
        .old
        .send_message(&overlap.threads[0], message("unheard"))
        .await
        .unwrap();
    overlap
        .new
        .send_message(&overlap.threads[1], message("fresh"))
        .await
        .unwrap();
    wait(&overlap.store, &overlap.threads[1], RunStatus::Done).await;
    assert_eq!(
        overlap
            .store
            .last_reply(&overlap.threads[1])
            .await
            .unwrap()
            .unwrap(),
        "new:fresh"
    );
    assert_eq!(overlap.new_starts.load(Ordering::SeqCst), 1);
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn generations_cancelling_each_others_threads_at_once_both_finish() {
    let overlap = overlap(&["hold"]).await;
    overlap
        .new
        .send_message(&overlap.threads[1], message("hold"))
        .await
        .unwrap();
    wait(&overlap.store, &overlap.threads[1], RunStatus::Running).await;
    let (on_old, on_new) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            overlap.new.cancel(&overlap.threads[0]),
            overlap.old.cancel(&overlap.threads[1]),
        )
    })
    .await
    .unwrap();
    on_old.unwrap();
    on_new.unwrap();
    wait(&overlap.store, &overlap.threads[0], RunStatus::Cancelled).await;
    wait(&overlap.store, &overlap.threads[1], RunStatus::Cancelled).await;
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_pressed_on_the_new_generation_reaches_the_one_winding_down_the_stop() {
    let overlap = overlap(&["linger"]).await;
    overlapping(&overlap.new).await;
    overlap.new.cancel(&overlap.threads[0]).await.unwrap();
    wait(&overlap.store, &overlap.threads[0], RunStatus::Cancelled).await;
    assert!(
        overlap.old.is_live(&overlap.threads[0]),
        "the old generation still winds the stop down"
    );

    overlap
        .new
        .continue_turn(&overlap.threads[0])
        .await
        .expect("Continue goes to the generation that owns the thread");
    overlap.release.notify_one();

    test_support::wait::eventually(
        "the stopped turn to carry on",
        Duration::from_secs(10),
        || async {
            overlap
                .store
                .latest_run(&overlap.threads[0])
                .await
                .unwrap()
                .is_some_and(|run| {
                    run.status() == RunStatus::Done
                        && run.continuation == Some(artisan_api::Continuation::Requested)
                })
        },
    )
    .await;
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_the_old_generation_finishes_stops_showing_as_working_on_the_new_one() {
    let overlap = overlap(&["hold"]).await;
    let thread = &overlap.threads[0];
    let mut watching = overlap.new.generation().unwrap().watch();
    assert!(overlap.new.is_live(thread));

    overlap.old.cancel(thread).await.unwrap();

    test_support::wait::within(
        "the new generation to see the old one let go of the thread",
        test_support::wait::LIVENESS,
        async {
            while overlap.new.is_live(thread) {
                watching.changed().await.unwrap();
            }
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lone_generation_streams_what_it_stores_without_a_reload() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    drop(Store::open(data).unwrap());
    let registry = Registry::open(data).unwrap();
    let (hub, _) = generation(
        data,
        &registry,
        "lone",
        Arc::new(AtomicUsize::new(0)),
        Arc::default(),
    )
    .await;
    let member = hub.generation().unwrap().member().clone();
    runtime::request(&member, &Command::Activate).await.unwrap();
    registry.promote(&member).unwrap();
    let mut events = hub.store().subscribe();
    let id = ProjectId::new();
    hub.store()
        .create_project(CreateProject {
            id: id.clone(),
            path: data.display().to_string(),
            name: None,
        })
        .await
        .unwrap();

    test_support::wait::within(
        "the stored project to reach the event stream",
        test_support::wait::LIVENESS,
        async {
            loop {
                if matches!(&events.recv().await.unwrap().event, artisan_api::Event::Project { project } if project.id == id)
                {
                    break;
                }
            }
        },
    )
    .await;
    runtime::request(&member, &Command::Stop).await.unwrap();
}

fn suggestion(text: &str) -> artisan_api::Event {
    artisan_api::Event::Suggestion {
        thread_id: ThreadId::from("anywhere"),
        text: Some(text.to_owned()),
    }
}

async fn suggestions_through(
    events: &mut forge_store::Subscription,
    last: &str,
) -> Vec<Option<String>> {
    test_support::wait::within(
        "a suggestion from the other generation",
        test_support::wait::LIVENESS,
        async {
            let mut seen = Vec::new();
            loop {
                let published = events.recv().await.expect("the store stays open");
                if let artisan_api::Event::Suggestion { text, .. } = &published.event {
                    seen.push(text.clone());
                    if text.as_deref() == Some(last) {
                        return seen;
                    }
                }
            }
        },
    )
    .await
}

async fn relaying_both_ways(overlap: &Overlap) {
    relaying(&overlap.old, &overlap.new).await;
    relaying(&overlap.new, &overlap.old).await;
}

async fn relaying(from: &Hub, to: &Hub) {
    let mut arriving = to.store().subscribe();
    test_support::wait::within(
        "live events to reach the other generation",
        test_support::wait::LIVENESS,
        async {
            let mut probes = tokio::time::interval(Duration::from_millis(20));
            loop {
                tokio::select! {
                    _ = probes.tick() => from.store().publish_live(artisan_api::Event::Setting {
                        key: "probe".into(),
                        value: serde_json::Value::Null,
                    }),
                    published = arriving.recv() => if matches!(
                        &published.expect("the store stays open").event,
                        artisan_api::Event::Setting { key, .. } if key == "probe"
                    ) {
                        return;
                    },
                }
            }
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_first_registry_read_does_not_strand_the_live_relay() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    let (store, _) = generation_threads(data, 0).await;
    let registry = Registry::open(data).unwrap();
    let (old, _) = generation(data, &registry, "old", Arc::default(), Arc::default()).await;
    let (new, _) = generation(data, &registry, "new", Arc::default(), Arc::default()).await;

    let member = new.generation().unwrap().member();
    let file = registry
        .root()
        .join("generations")
        .join(&member.id)
        .with_extension("json");
    let registration = std::fs::read(&file).unwrap();
    std::fs::write(&file, "{").unwrap();
    let committed = store
        .set_setting("during-handover".into(), true.into())
        .await
        .unwrap();
    old.generation()
        .unwrap()
        .set_phase(runtime::Phase::Draining);
    test_support::wait::eventually(
        "the first handover sync",
        Duration::from_secs(10),
        || async { old.store().head() >= committed },
    )
    .await;
    std::fs::write(file, registration).unwrap();

    relaying(&new, &old).await;
    runtime::request(member, &Command::Stop).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_delta_arrives_once_on_each_of_two_generations() {
    let overlap = overlap(&["hold"]).await;
    overlapping(&overlap.new).await;
    overlapping(&overlap.old).await;
    relaying_both_ways(&overlap).await;
    let mut on_old = overlap.old.store().subscribe();
    let mut on_new = overlap.new.store().subscribe();

    overlap.old.store().publish_live(suggestion("from old"));
    let mut seen_on_new = suggestions_through(&mut on_new, "from old").await;
    overlap.new.store().publish_live(suggestion("from new"));
    let seen_on_old = suggestions_through(&mut on_old, "from new").await;
    overlap.old.store().publish_live(suggestion("last"));
    seen_on_new.extend(suggestions_through(&mut on_new, "last").await);

    let texts = |texts: &[&str]| -> Vec<Option<String>> {
        texts.iter().map(|text| Some((*text).to_owned())).collect()
    };
    assert_eq!(seen_on_old, texts(&["from old", "from new"]));
    assert_eq!(seen_on_new, texts(&["from old", "from new", "last"]));
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_one_generation_commits_reaches_the_other_ones_clients_once_and_in_order() {
    let overlap = overlap(&["hold"]).await;
    overlapping(&overlap.new).await;
    overlapping(&overlap.old).await;
    relaying_both_ways(&overlap).await;
    let mut on_new = overlap.new.store().subscribe();

    for number in 0..20 {
        overlap
            .old
            .store()
            .set_setting(format!("number-{number}"), number.into())
            .await
            .unwrap();
    }

    let mut arrived = Vec::new();
    test_support::wait::within(
        "the old generation's settings to reach the new one",
        test_support::wait::LIVENESS,
        async {
            while arrived.len() < 20 {
                let published = on_new.recv().await.unwrap();
                if let (Some(seq), artisan_api::Event::Setting { value, .. }) =
                    (published.seq, &published.event)
                {
                    arrived.push((seq, value.as_u64().unwrap()));
                }
            }
        },
    )
    .await;
    assert!(arrived.is_sorted_by(|a, b| a.0 < b.0), "{arrived:?}");
    assert_eq!(
        arrived
            .iter()
            .map(|(_, number)| *number)
            .collect::<Vec<_>>(),
        (0..20).collect::<Vec<_>>()
    );
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_failed_read_of_another_generations_commits_is_retried_later_and_loses_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let start = store.head();
    let mut changes = store.subscribe();
    let other = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    let theirs = |seq, value| {
        other
            .execute(
                include_str!("generation/save_setting.sql"),
                (format!("theirs-{seq}"), seq, value),
            )
            .unwrap();
    };
    theirs(start + 1, "1");
    theirs(start + 2, "{");

    let began = tokio::time::Instant::now();
    let mut reads = PeerReads::Working;
    for waited in [0, 50, 150] {
        reads = reads.publish(&store).await;
        assert!(matches!(reads, PeerReads::Failing { .. }));
        assert_eq!(began.elapsed(), Duration::from_millis(waited));
        reads.due().await;
    }
    theirs(start + 2, "2");
    theirs(start + 3, "3");
    reads = reads.publish(&store).await;

    assert_eq!(reads, PeerReads::Working);
    for seq in start + 1..=start + 3 {
        assert_eq!(changes.recv().await.unwrap().seq, Some(seq));
    }
    assert!(changes.is_empty());
}

#[tokio::test(start_paused = true)]
async fn writes_during_a_failing_read_do_not_postpone_its_retry() {
    const WRITES: u64 = 20;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let start = store.head();
    let mut changes = store.subscribe();
    let other = rusqlite::Connection::open(directory.path().join("forge.sqlite3")).unwrap();
    let theirs = |value| {
        other
            .execute(
                include_str!("generation/save_setting.sql"),
                ("theirs", start + 1, value),
            )
            .unwrap();
    };
    theirs("{");
    let committed = Arc::new(Notify::new());
    let stop = tokio_util::sync::CancellationToken::new();
    let publishing = tokio::spawn({
        let (store, committed, stop) = (store.clone(), Arc::clone(&committed), stop.clone());
        async move { publish_peer_commits(&store, &committed, &stop).await }
    });
    let (resume_clock, clock_held) = std::sync::mpsc::channel::<()>();
    let holding_clock = tokio::task::spawn_blocking(move || clock_held.recv());

    let began = tokio::time::Instant::now();
    for number in 0..WRITES {
        store
            .set_setting(format!("mine-{number}"), number.into())
            .await
            .unwrap();
        committed.notify_one();
        tokio::task::yield_now().await;
    }
    theirs("1");
    assert!(changes.is_empty(), "nothing overtakes the unread change");
    drop(resume_clock);
    holding_clock.await.unwrap().unwrap_err();

    for seq in start + 1..=start + 1 + WRITES {
        assert_eq!(changes.recv().await.unwrap().seq, Some(seq));
    }
    assert_eq!(began.elapsed(), Duration::from_millis(50));
    stop.cancel();
    publishing.await.unwrap();
}

fn stored(
    thread: &ThreadId,
    run: Option<artisan_api::RunId>,
    status: Status,
    kind: ItemKind,
) -> forge_store::NewItem {
    forge_store::NewItem {
        id: ItemId::new(),
        thread_id: thread.clone(),
        run_id: run,
        parent_id: None,
        native_id: None,
        status,
        kind,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_run_on_the_old_generation_does_not_make_the_new_one_look_for_work_per_item() {
    const ITEMS: u64 = 200;
    let overlap = overlap(&["hold"]).await;
    let thread = &overlap.threads[0];
    awaiting_question(&overlap.store).await;
    overlapping(&overlap.new).await;
    relaying_both_ways(&overlap).await;
    let run = overlap.store.latest_run(thread).await.unwrap().unwrap();
    let mut on_new = overlap.new.store().subscribe_peer_commits();

    let before = overlap.new.store().read_count();
    for number in 0..ITEMS {
        let item = overlap
            .old
            .store()
            .upsert_item(stored(
                thread,
                Some(run.id.clone()),
                Status::Done,
                ItemKind::AssistantMessage {
                    text: format!("step {number}").into(),
                    phase: Phase::Commentary,
                },
            ))
            .await
            .unwrap();
        test_support::wait::within(
            "the item to reach the new generation",
            test_support::wait::LIVENESS,
            async { while on_new.recv().await.unwrap().seq != Some(item.seq) {} },
        )
        .await;
    }

    let reads = overlap.new.store().read_count() - before;
    assert!(
        reads < ITEMS / 10,
        "{reads} reads for {ITEMS} items of a run the new generation does not own"
    );
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_the_old_generation_stores_for_an_idle_thread_starts_a_turn_on_the_new_one() {
    let overlap = overlap(&["hold"]).await;
    let thread = &overlap.threads[1];
    overlapping(&overlap.new).await;
    relaying_both_ways(&overlap).await;

    overlap
        .old
        .store()
        .insert_user_message(stored(
            thread,
            None,
            Status::Running,
            ItemKind::UserMessage {
                text: "fresh".into(),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: None,
            },
        ))
        .await
        .unwrap();
    wait(&overlap.store, thread, RunStatus::Done).await;
    assert_eq!(
        overlap.store.last_reply(thread).await.unwrap().unwrap(),
        "new:fresh"
    );
    assert_eq!(overlap.new_starts.load(Ordering::SeqCst), 1);
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_for_a_thread_on_the_new_generation_ends_when_the_old_one_stores_a_question() {
    let overlap = overlap(&["hold"]).await;
    let thread = &overlap.threads[1];
    overlapping(&overlap.new).await;
    relaying_both_ways(&overlap).await;
    let before = overlap.new.store().read_count();
    let watching = tokio::spawn({
        let (hub, thread) = (overlap.new.clone(), thread.clone());
        async move {
            hub.watch_thread(
                &thread,
                artisan_api::PeerWatch {
                    after: Some(artisan_api::AgentState::Cancelled),
                    wait_seconds: 3600,
                },
            )
            .await
        }
    });
    test_support::wait::eventually(
        "the watch to request the thread context and idle activity",
        Duration::from_secs(10),
        || async { overlap.new.store().read_count() >= before + 2 },
    )
    .await;
    assert!(
        !watching.is_finished(),
        "the peer is still waiting for a change"
    );
    overlap
        .old
        .store()
        .upsert_item(stored(
            thread,
            None,
            Status::AwaitingUser,
            ItemKind::Plan {
                steps: Vec::new().into(),
                proposal: Some("wait for me".into()),
                approval: None,
            },
        ))
        .await
        .unwrap();

    let peer = test_support::wait::within(
        "the wait to end well before its own deadline",
        Duration::from_secs(10),
        watching,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(peer.state, artisan_api::AgentState::WaitingForUser);
    runtime::request(&overlap.new_member, &Command::Stop)
        .await
        .unwrap();
}
