use super::*;
use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, Envelope, Event, ItemId, PairRequest,
    ProjectId, RunStatus, SendMessage, State, ThreadId,
};
use std::time::Duration;

pub(crate) struct Device {
    http: reqwest::Client,
    base: String,
}

fn device(forge_certificate: &str, address: SocketAddr) -> Device {
    let identity = Identity::generate("artisan-editor").unwrap();
    let config =
        tls::client_config(&identity, tls::fingerprint_of(forge_certificate).unwrap()).unwrap();
    let http = reqwest::Client::builder()
        .use_preconfigured_tls(config)
        .build()
        .unwrap();
    Device {
        http,
        base: format!("https://localhost:{}", address.port()),
    }
}

impl Device {
    async fn resource_endpoint(&self, project_dir: &Path) -> String {
        let project = CreateProject {
            id: ProjectId::new(),
            path: project_dir.display().to_string(),
            name: None,
        };
        assert!(
            self.http
                .post(self.url("/projects"))
                .json(&project)
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let thread = CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        };
        assert!(
            self.http
                .post(self.url("/threads"))
                .json(&thread)
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        self.url(&format!("/threads/{}/resource", thread.id))
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub(crate) const fn http(&self) -> &reqwest::Client {
        &self.http
    }
}

fn ml_dsa_device(forge_certificate: &str, address: SocketAddr) -> Device {
    let identity = Identity::generate_ml_dsa("artisan-editor").unwrap();
    let config =
        tls::client_config(&identity, tls::ml_dsa_pin(forge_certificate).unwrap()).unwrap();
    Device {
        http: reqwest::Client::builder()
            .use_preconfigured_tls(config)
            .build()
            .unwrap(),
        base: format!("https://localhost:{}", address.port()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_moves_to_ml_dsa_before_its_old_certificate_is_retired() {
    let (_dir, address, store) = forge().await;
    let kept = paired(&store, address, "another device").await;
    let old_identity = Identity::generate("artisan-editor").unwrap();
    let invited = invite(&store).await.unwrap();
    let pin = tls::fingerprint_of(&invited.forge_certificate).unwrap();
    let old = Device {
        http: reqwest::Client::builder()
            .use_preconfigured_tls(tls::client_config(&old_identity, &pin).unwrap())
            .build()
            .unwrap(),
        base: format!("https://localhost:{}", address.port()),
    };
    let new = ml_dsa_device(&invited.forge_ml_dsa_certificate, address);
    let retired = artisan_api::RetireCertificate {
        certificate: old_identity.certificate.clone(),
    };
    let state = |device: &Device| device.http.get(device.url("/state")).send();
    let retire = |device: &Device| {
        device
            .http
            .post(device.url("/pair/retire"))
            .json(&retired)
            .send()
    };
    let codes = [invited.code, invite(&store).await.unwrap().code];
    for (device, code) in [&old, &new].into_iter().zip(codes) {
        assert_eq!(state(device).await.unwrap().status(), 401);
        assert_eq!(retire(device).await.unwrap().status(), 401);
        let pair = PairRequest {
            code,
            device_name: "editor".into(),
        };
        let paired = device.http.post(device.url("/pair")).json(&pair).send();
        assert_eq!(paired.await.unwrap().status(), 200);
    }
    assert_eq!(
        state(&old).await.unwrap().status(),
        200,
        "the open connection survives the move"
    );
    assert_eq!(
        retire(&old).await.unwrap().status(),
        204,
        "a device never retires the certificate it connects with"
    );
    assert_eq!(state(&old).await.unwrap().status(), 200);

    for _ in 0..2 {
        assert_eq!(retire(&new).await.unwrap().status(), 204);
    }
    assert_eq!(state(&old).await.unwrap().status(), 401);
    assert_eq!(state(&new).await.unwrap().status(), 200);
    assert_eq!(state(&kept).await.unwrap().status(), 200);
}

pub(crate) async fn paired(store: &Store, address: SocketAddr, name: &str) -> Device {
    let invite = invite(store).await.unwrap();
    let editor = device(&invite.forge_certificate, address);
    let pair = PairRequest {
        code: invite.code,
        device_name: name.into(),
    };
    let paired = editor
        .http
        .post(editor.url("/pair"))
        .json(&pair)
        .send()
        .await
        .unwrap();
    assert!(paired.status().is_success());
    editor
}

async fn project_with_harness(
    data: &Path,
    harness: Arc<dyn forge_engines::Harness>,
) -> (
    Hub,
    Store,
    artisan_api::Project,
    CancellationToken,
    tokio::task::JoinHandle<()>,
) {
    let server = start_with_harness(
        ServeConfig {
            data_dir: data.to_path_buf(),
            listen: "127.0.0.1:0".parse().unwrap(),
        },
        Arc::new(move |_| Arc::clone(&harness)),
        forge_store::Environment::system(),
    )
    .await
    .unwrap();
    let hub = server.hub.clone();
    let store = server.store().clone();
    let stop = CancellationToken::new();
    let serving = tokio::spawn(server.run_until(stop.clone().cancelled_owned()));
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: data.display().to_string(),
            name: None,
        })
        .await
        .unwrap();
    (hub, store, project, stop, serving)
}

async fn bound_forge() -> (tempfile::TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    let mut last_error = None;
    let mut server = None;
    for _ in 0..16 {
        match start(ServeConfig {
            data_dir: dir.path().join("forge"),
            listen: test_support::net::free_port_pair().into(),
        })
        .await
        {
            Ok(started) => {
                server = Some(started);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let server = server.unwrap_or_else(|| {
        panic!(
            "start test forge: {}",
            last_error.expect("at least one attempt")
        )
    });
    (dir, server)
}

#[tokio::test]
async fn dropping_forge_releases_the_browser_port_for_its_replacement() {
    let (_dir, server) = bound_forge().await;
    let browsers = forge_browser::address_for(server.local_addr().unwrap());
    test_support::wait::eventually(
        "the browser listener to accept connections",
        Duration::from_secs(10),
        || async { tokio::net::TcpStream::connect(browsers).await.is_ok() },
    )
    .await;
    drop(server);
    test_support::wait::eventually(
        "a replacement Forge to bind the browser port",
        Duration::from_secs(10),
        || async { TcpListener::bind(browsers).await.is_ok() },
    )
    .await;
}

pub(crate) async fn forge() -> (tempfile::TempDir, SocketAddr, Store) {
    let (dir, server) = bound_forge().await;
    let address = server.local_addr().unwrap();
    let store = server.store().clone();
    tokio::spawn(server.run());
    (dir, address, store)
}

pub(crate) async fn read_events(
    response: reqwest::Response,
    what: &str,
    stop: impl Fn(&Envelope) -> bool,
) -> Vec<Envelope> {
    test_support::sse::read_until(response.bytes_stream(), what, Duration::from_secs(10), stop)
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_icon_can_be_retried_after_blob_storage_recovers() {
    let (dir, address, store) = forge().await;
    let editor = paired(&store, address, "Icon test").await;
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: dir.path().display().to_string(),
            name: None,
        })
        .await
        .unwrap();
    let pixels = [14_u8, 173, 217].repeat(8 * 8);
    let icon = webp::Encoder::from_rgb(&pixels, 8, 8).encode_lossless();
    std::fs::create_dir(dir.path().join(".artisan")).unwrap();
    std::fs::write(dir.path().join(".artisan/icon.webp"), &*icon).unwrap();
    let endpoint = editor.url(&format!("/projects/{}/icon", project.id));
    let fetch = || async {
        editor
            .http
            .get(&endpoint)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Option<artisan_api::BlobRef>>()
            .await
            .unwrap()
    };

    let blobs = store.blob_dir();
    let saved = dir.path().join("saved");
    std::fs::create_dir_all(blobs).unwrap();
    std::fs::rename(blobs, &saved).unwrap();
    std::fs::write(blobs, "occupied").unwrap();
    assert!(fetch().await.is_none());

    std::fs::remove_file(blobs).unwrap();
    std::fs::rename(saved, blobs).unwrap();
    let recovered = fetch().await.expect("recover the unchanged project icon");
    assert_eq!(
        std::fs::read(store.blob_path(&recovered.hash).unwrap()).unwrap(),
        &*icon
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_rate_limits_after_five_attempts_from_one_peer() {
    let (_dir, address, store) = forge().await;
    let invite = invite(&store).await.unwrap();
    let attacker = device(&invite.forge_certificate, address);
    for _ in 0..5 {
        let response = attacker
            .http
            .post(attacker.url("/pair"))
            .json(&PairRequest {
                code: "WRONG000".into(),
                device_name: "attacker".into(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
    }
    let limited = attacker
        .http
        .post(attacker.url("/pair"))
        .json(&PairRequest {
            code: invite.code,
            device_name: "attacker".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        limited.status(),
        401,
        "a peer over its pairing attempt budget is refused even with a valid code"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[expect(clippy::too_many_lines, reason = "one scenario walked step by step")]
async fn a_paired_device_sends_a_message_and_follows_the_run() {
    let (_dir, address, store) = forge().await;
    let invite = invite(&store).await.unwrap();
    let editor = device(&invite.forge_certificate, address);

    let refused = editor.http.get(editor.url("/state")).send().await.unwrap();
    assert_eq!(refused.status(), 401);

    let pair = PairRequest {
        code: invite.code.to_lowercase(),
        device_name: "laptop".into(),
    };
    let paired = editor
        .http
        .post(editor.url("/pair"))
        .json(&pair)
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), 200);
    let again = editor
        .http
        .post(editor.url("/pair"))
        .json(&pair)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 401, "a code works once");

    let body = editor
        .http
        .get(editor.url("/state"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let forge = identities(&store).await.unwrap();
    assert!(
        [forge.classical, forge.ml_dsa]
            .iter()
            .all(|identity| !body.contains(identity.key.expose())),
        "Forge's private key never reaches a client"
    );
    let state: State = serde_json::from_str(&body).unwrap();
    let since = state.head;

    let missing_project = CreateThread {
        id: ThreadId::new(),
        project_id: ProjectId::new(),
        config: EngineConfig::new(EngineId::Claude),
        title: None,
        parent_thread_id: None,
        spawned_by: None,
    };
    let missing = editor
        .http
        .post(editor.url("/threads"))
        .json(&missing_project)
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
    assert_eq!(
        missing
            .json::<artisan_api::ApiError>()
            .await
            .unwrap()
            .failure,
        artisan_api::Failure::Project(artisan_api::ProjectFailure::NotFound {
            project: missing_project.project_id.clone(),
        }),
    );
    assert_eq!(store.head(), since, "canonical rejection performs no write");

    let refused_skill = editor
        .http
        .post(editor.url("/skills/no-such-artisan-skill/disable"))
        .send()
        .await
        .unwrap();
    assert_eq!(refused_skill.status(), 409);
    assert_eq!(
        refused_skill
            .json::<artisan_api::ApiError>()
            .await
            .unwrap()
            .failure,
        artisan_api::Failure::Extension(artisan_api::ExtensionFailure::Unmanaged {
            skill: "no-such-artisan-skill".into(),
        }),
    );
    assert_eq!(store.head(), since, "extension refusal performs no write");

    let project = CreateProject {
        id: ProjectId::new(),
        path: std::env::temp_dir().display().to_string(),
        name: None,
    };
    assert!(
        editor
            .http
            .post(editor.url("/projects"))
            .json(&project)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let thread = CreateThread {
        id: ThreadId::new(),
        project_id: project.id.clone(),
        config: EngineConfig::new(EngineId::Claude),
        title: None,
        parent_thread_id: None,
        spawned_by: None,
    };
    assert!(
        editor
            .http
            .post(editor.url("/threads"))
            .json(&thread)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let message = SendMessage {
        draft: None,
        steer: artisan_api::Steer::Queue,
        id: ItemId::new(),
        text: "hello".into(),
        images: Vec::new(),
        config: None,
    };
    let engine_setting = editor.url(&format!("/settings/{}", EngineId::Claude.enabled_setting()));
    let messages = editor.url(&format!("/threads/{}/messages", thread.id));
    assert!(
        editor
            .http
            .put(&engine_setting)
            .json(&false)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let refused = editor
        .http
        .post(&messages)
        .json(&message)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 400);
    assert_eq!(
        refused
            .json::<artisan_api::ApiError>()
            .await
            .unwrap()
            .failure,
        artisan_api::Failure::Engine(artisan_api::EngineFailure::Disabled {
            engine: EngineId::Claude,
        }),
    );
    assert!(store.item(&message.id).await.unwrap().is_none());
    assert!(
        editor
            .http
            .put(&engine_setting)
            .json(&true)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let sent = editor
        .http
        .post(editor.url(&format!("/threads/{}/messages", thread.id)))
        .json(&message)
        .send()
        .await
        .unwrap();
    assert!(sent.status().is_success());

    let stream = editor
        .http
        .get(editor.url(&format!("/events?since={since}")))
        .send()
        .await
        .unwrap();
    let events = read_events(
        stream,
        "the failed run",
        |envelope| matches!(&envelope.event, Event::Run { run } if run.status() == RunStatus::Failed),
    )
    .await;
    assert!(matches!(events[0].event, Event::Hello { .. }));
    let failed = events.iter().find_map(|envelope| {
        if let Event::Run { run } = &envelope.event
            && run.status() == RunStatus::Failed
        {
            run.error()
        } else {
            None
        }
    });
    assert_eq!(failed, Some("Claude Code is not installed"));
    let seqs: Vec<_> = events.iter().filter_map(|envelope| envelope.seq).collect();
    assert!(
        seqs.windows(2).all(|pair| pair[0] < pair[1]),
        "stored changes arrive in seq order"
    );
    assert!(seqs.first().is_some_and(|first| *first > since));

    let last = *seqs.last().unwrap();
    let stream = editor
        .http
        .get(editor.url(&format!("/events?since={last}")))
        .send()
        .await
        .unwrap();
    let events = read_events(stream, "the engine status after resuming", |envelope| {
        matches!(envelope.event, Event::Engine { .. })
    })
    .await;
    assert!(
        matches!(events[0].event, Event::Hello { .. }),
        "a resumed stream opens with Hello"
    );
    assert!(
        matches!(
            events.last().map(|envelope| &envelope.event),
            Some(Event::Engine { .. })
        ),
        "a resumed stream still delivers live engine status"
    );
    assert!(
        events
            .iter()
            .all(|envelope| envelope.seq.is_none_or(|seq| seq > last)),
        "resume cannot replay any old change"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[expect(clippy::too_many_lines, reason = "one scenario walked step by step")]
async fn rich_resources_use_the_paired_forge_project_and_reject_non_regular_files() {
    let (dir, address, store) = forge().await;
    let editor = paired(&store, address, "resource fixture").await;
    let project_dir = dir.path().join("owning-forge-project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let filename = project_dir.join("reference with spaces.txt");
    std::fs::write(&filename, b"owned by this Forge\n").unwrap();
    let endpoint = editor.resource_endpoint(&project_dir).await;
    for path in [
        "reference with spaces.txt".to_owned(),
        url::Url::from_file_path(&filename).unwrap().to_string(),
    ] {
        let response = editor
            .http
            .get(&endpoint)
            .query(&[("path", path)])
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        assert_eq!(
            &response.bytes().await.unwrap()[..],
            b"owned by this Forge\n"
        );
    }
    let directory = editor
        .http
        .get(&endpoint)
        .query(&[("path", ".")])
        .send()
        .await
        .unwrap();
    assert_eq!(directory.status(), 400);
    let oversized = project_dir.join("oversized.bin");
    let offset = 129 * 1024 * 1024_u64;
    {
        use std::io::{Seek as _, SeekFrom, Write as _};
        let mut file = std::fs::File::create(&oversized).unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(b"last page").unwrap();
    }
    assert_eq!(
        editor
            .http
            .get(&endpoint)
            .query(&[("path", "oversized.bin")])
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let page = editor
        .http
        .get(&endpoint)
        .query(&[("path", "oversized.bin")])
        .query(&[("offset", offset)])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<artisan_api::ResourceRange>()
        .await
        .unwrap();
    assert_eq!(page.start, offset);
    assert_eq!(page.version.size, offset + 9);
    assert_eq!(page.bytes, b"last page");
    let outside = tempfile::tempdir().unwrap();
    let notes = outside.path().join("notes.txt");
    std::fs::write(&notes, b"unrelated notes").unwrap();
    let page = editor
        .http
        .get(&endpoint)
        .query(&[("path", &notes)])
        .query(&[("offset", 10)])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<artisan_api::ResourceRange>()
        .await
        .unwrap();
    assert_eq!(page.bytes, b"notes");
    assert_eq!(
        editor
            .http
            .get(&endpoint)
            .query(&[("path", "missing.bin")])
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let shown = [
        ("path", "reference with spaces.txt"),
        ("item", "0196f3f0-0000-7000-8000-000000000001"),
    ];
    let first_view = editor
        .http
        .get(&endpoint)
        .query(&shown)
        .send()
        .await
        .unwrap();
    assert!(first_view.status().is_success());
    std::fs::remove_file(&filename).unwrap();
    for query in [&shown[..], &shown[..1]] {
        assert_eq!(
            editor
                .http
                .get(&endpoint)
                .query(query)
                .send()
                .await
                .unwrap()
                .status(),
            404,
            "a reply from after capture-at-publish shows the file as it is now"
        );
    }
    #[cfg(unix)]
    {
        let fifo = project_dir.join("waiting-pipe");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        let response = tokio::time::timeout(
            Duration::from_secs(2),
            editor
                .http
                .get(&endpoint)
                .query(&[("path", "waiting-pipe")])
                .send(),
        )
        .await
        .expect("FIFO must be rejected before waiting for a writer")
        .unwrap();
        assert_eq!(response.status(), 400);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[expect(clippy::too_many_lines, reason = "one scenario walked step by step")]
async fn refusals_name_what_is_missing_or_stale_and_which_route_accepts_a_setting() {
    let (_dir, address, store) = forge().await;
    let invite = invite(&store).await.unwrap();
    let editor = device(&invite.forge_certificate, address);
    let pair = PairRequest {
        code: invite.code,
        device_name: "refusals".into(),
    };
    let paired = editor.http.post(editor.url("/pair")).json(&pair);
    assert!(paired.send().await.unwrap().status().is_success());

    let peer_read = editor.url("/threads/no-such-thread/read");
    for request in [
        editor.http.get(editor.url("/threads/no-such-thread")),
        editor.http.post(&peer_read).json(&serde_json::json!({})),
        editor
            .http
            .post(&peer_read)
            .json(&serde_json::json!({"item":"missing"})),
        editor
            .http
            .post(&peer_read)
            .json(&serde_json::json!({"limit":"bad"})),
    ] {
        let missing = request.send().await.unwrap();
        assert_eq!(missing.status(), 404);
        let error: artisan_api::ApiError = missing.json().await.unwrap();
        assert_eq!(
            error.failure,
            artisan_api::Failure::Thread(artisan_api::ThreadFailure::NotFound {
                thread: ThreadId("no-such-thread".into()),
            })
        );
    }

    let answer = artisan_api::Answer::Approval {
        decision: artisan_api::Decision::AllowOnce,
    };
    let unknown = editor
        .http
        .post(editor.url("/items/no-such-item/answer"))
        .json(&answer)
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), 404);
    assert_eq!(
        unknown
            .json::<artisan_api::ApiError>()
            .await
            .unwrap()
            .failure,
        artisan_api::Failure::Thread(artisan_api::ThreadFailure::ItemNotFound {
            item: ItemId("no-such-item".into()),
        })
    );

    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/refusals".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            title: None,
            config: EngineConfig::new(EngineId::Claude),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let said = store
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: thread.id,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: artisan_api::Status::Done,
            kind: artisan_api::ItemKind::AssistantMessage {
                text: "done".into(),
                phase: artisan_api::Phase::Final,
            },
        })
        .await
        .unwrap();
    let peer_read = editor.url(&format!("/threads/{}/read", said.thread_id));
    for query in [
        serde_json::json!({"thread":"no-such-thread"}),
        serde_json::json!({"item":said.id}),
    ] {
        let reply = editor
            .http
            .post(&peer_read)
            .json(&query)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<artisan_api::PeerRead>()
            .await
            .unwrap();
        assert!(reply.text.contains("done"));
    }
    let stale = editor
        .http
        .post(editor.url(&format!("/items/{}/answer", said.id)))
        .json(&answer)
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), 409);
    assert_eq!(
        stale.json::<artisan_api::ApiError>().await.unwrap().failure,
        artisan_api::Failure::Run(artisan_api::RunFailure::AnswerRefused {
            item: Some(said.id.clone()),
            reason: artisan_api::AnswerRefusal::NotAnApproval,
        })
    );
    let not_a_question = editor
        .http
        .post(editor.url(&format!("/items/{}/answer", said.id)))
        .json(&artisan_api::Answer::Question {
            answers: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        not_a_question.status(),
        409,
        "the store's refusal reaches the Editor as a conflict"
    );
    assert_eq!(
        not_a_question
            .json::<artisan_api::ApiError>()
            .await
            .unwrap()
            .failure,
        artisan_api::Failure::Run(artisan_api::RunFailure::AnswerRefused {
            item: Some(said.id.clone()),
            reason: artisan_api::AnswerRefusal::NotAQuestion,
        })
    );

    let raw = editor
        .http
        .put(editor.url("/settings/global_prompt"))
        .json(&serde_json::json!("unversioned"))
        .send()
        .await
        .unwrap();
    assert_eq!(raw.status(), 400);
    assert!(
        matches!(
            raw.json::<artisan_api::ApiError>().await.unwrap().failure,
            artisan_api::Failure::Setting(artisan_api::SettingFailure::OwnRoute { key, .. })
                if key == "global_prompt"
        ),
        "a setting with its own route names that route"
    );
    assert_ne!(
        store.setting("global_prompt").await.unwrap(),
        Some(serde_json::json!("unversioned"))
    );

    let off = editor
        .http
        .put(editor.url("/settings/you_should_know"))
        .json(&serde_json::json!(false))
        .send()
        .await
        .unwrap();
    assert_eq!(off.status(), 200);
    let saved: artisan_api::SettingSaved = off.json().await.unwrap();
    assert_eq!(
        store.setting("you_should_know").await.unwrap(),
        Some(serde_json::json!(false))
    );
    let after_save: State = editor
        .http
        .get(editor.url("/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        saved.revision, after_save.head,
        "a save answers with the revision its change streams under"
    );
    let streamed = store
        .changes_since(0, 10_000)
        .await
        .unwrap()
        .expect("the change log reaches back to the start")
        .into_iter()
        .rev()
        .find(|envelope| {
            matches!(
                &envelope.event,
                Event::Setting { key, value }
                    if key == "you_should_know" && *value == serde_json::json!(false)
            )
        })
        .expect("the save streams as a setting event");
    assert_eq!(
        streamed.seq,
        Some(saved.revision),
        "the save's revision is the seq of the event that streams it"
    );
    let unrelated = store
        .set_setting("summary_titles".into(), serde_json::json!(false))
        .await
        .unwrap();
    assert!(unrelated > saved.revision);
    let unchanged: artisan_api::SettingSaved = editor
        .http
        .put(editor.url("/settings/you_should_know"))
        .json(&serde_json::json!(false))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        unchanged.revision, unrelated,
        "a save that changes nothing answers with Forge's newest revision, which no later change can precede"
    );
    let garbled = editor
        .http
        .put(editor.url("/settings/suggestions"))
        .json(&serde_json::json!("off"))
        .send()
        .await
        .unwrap();
    assert_eq!(garbled.status(), 400);
    assert!(
        matches!(
            garbled.json::<artisan_api::ApiError>().await.unwrap().failure,
            artisan_api::Failure::Setting(artisan_api::SettingFailure::InvalidValue { key, .. })
                if key == "suggestions"
        ),
        "a garbled value names its setting"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_editor_saves_model_rules_and_invalid_edits_leave_the_last_good_revision() {
    use artisan_api::{
        ChoiceSemantic, CustomizationScope, Failure, MODEL_CUSTOMIZATIONS_KEY, ModelAxis,
        ModelCustomization, SettingFailure, SettingSaved, model_customizations,
        model_customizations_value,
    };
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "model picker").await;
    let url = editor.url(&format!("/settings/{MODEL_CUSTOMIZATIONS_KEY}"));
    let rule = ModelCustomization {
        name: "Review".into(),
        scope: CustomizationScope {
            harness: Some(EngineId::Codex),
            model: None,
        },
        axis: ModelAxis::Thinking,
        native_id: "high".into(),
        label: Some("Detailed".into()),
        semantic: Some(ChoiceSemantic::Native),
        hidden: Some(false),
    };
    let mut patch = model_customizations_value(vec![rule.clone()]).unwrap();
    let response = editor.http.put(&url).json(&patch).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let saved: SettingSaved = response.json().await.unwrap();
    patch["rules"][0]["axis"] = serde_json::json!("volume");
    let refused = editor.http.put(&url).json(&patch).send().await.unwrap();
    assert_eq!(refused.status(), 400);
    assert!(matches!(
        refused.json::<artisan_api::ApiError>().await.unwrap().failure,
        Failure::Setting(SettingFailure::InvalidValue { key, .. }) if key == MODEL_CUSTOMIZATIONS_KEY
    ));
    let state: State = editor
        .http
        .get(editor.url("/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state.head, saved.revision);
    assert_eq!(
        model_customizations(&state.settings[MODEL_CUSTOMIZATIONS_KEY]).unwrap(),
        [rule]
    );
    let empty = model_customizations_value(Vec::new()).unwrap();
    let cleared = editor.http.put(&url).json(&empty).send().await.unwrap();
    assert_eq!(cleared.status(), 200);
    assert_eq!(
        store.setting(MODEL_CUSTOMIZATIONS_KEY).await.unwrap(),
        Some(empty)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_store_answers_content_reads_as_internal_while_bad_ranges_stay_client_errors() {
    let (dir, address, store) = forge().await;
    let editor = paired(&store, address, "broken store").await;
    let source = artisan_api::ContentRef::from_text("a stored source").id;
    let get = |path: String| {
        let request = editor.http.get(editor.url(&path));
        async move { request.send().await.unwrap() }
    };
    let bad_page = format!("/content/{source}/index?format=markdown&limit=0");
    let rejected = get(bad_page.clone()).await;
    assert_eq!(rejected.status(), 400);
    let error: artisan_api::ApiError = rejected.json().await.unwrap();
    assert_eq!(error.code, artisan_api::ErrorCode::BadRequest);
    let disk = rusqlite::Connection::open(dir.path().join("forge").join("forge.sqlite3")).unwrap();
    disk.execute_batch(include_str!("hide_content.sql"))
        .unwrap();
    for path in [
        format!("/content/{source}/index?format=markdown"),
        format!("/content/{source}"),
        format!("/content/{source}/records"),
    ] {
        let response = get(path.clone()).await;
        let status = response.status();
        let error: artisan_api::ApiError = response.json().await.unwrap();
        assert_eq!(status, 500, "{path}: {}", error.message);
        assert_eq!(error.code, artisan_api::ErrorCode::Internal, "{path}");
    }
    assert_eq!(get(bad_page).await.status(), 400);
    assert_eq!(
        get(format!("/content/{source}?limit=1")).await.status(),
        400
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_editors_get_item_pages_and_events_zstd_compressed() {
    let (_dir, address, store) = forge().await;
    let invite = invite(&store).await.unwrap();
    let identity = Identity::generate("artisan-editor").unwrap();
    let fingerprint = tls::fingerprint_of(&invite.forge_certificate).unwrap();
    let client = |zstd: bool| {
        reqwest::Client::builder()
            .use_preconfigured_tls(tls::client_config(&identity, &fingerprint).unwrap())
            .zstd(zstd)
            .build()
            .unwrap()
    };
    let (editor, wire) = (client(true), client(false));
    let url = |path: &str| format!("https://localhost:{}{path}", address.port());
    let pair = PairRequest {
        code: invite.code,
        device_name: "compression".into(),
    };
    assert!(
        editor
            .post(url("/pair"))
            .json(&pair)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/compression".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            title: None,
            config: EngineConfig::new(EngineId::Claude),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    for reply in 0..40 {
        store
            .upsert_item(forge_store::NewItem {
                id: ItemId::new(),
                thread_id: thread.id.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: artisan_api::Status::Done,
                kind: artisan_api::ItemKind::AssistantMessage {
                    text: format!("Reply {reply}: the build passed and the tests are green.")
                        .into(),
                    phase: artisan_api::Phase::Final,
                },
            })
            .await
            .unwrap();
    }
    let items = url(&format!("/threads/{}/items?limit=40", thread.id));
    let compressed = wire
        .get(&items)
        .header("accept-encoding", "zstd")
        .send()
        .await
        .unwrap();
    assert_eq!(compressed.headers()["content-encoding"], "zstd");
    let plain = wire.get(&items).send().await.unwrap();
    assert!(plain.headers().get("content-encoding").is_none());
    let plain = plain.bytes().await.unwrap();
    let page: artisan_api::ItemsPage = editor
        .get(&items)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let expected: artisan_api::ItemsPage = serde_json::from_slice(&plain).unwrap();
    assert_eq!(page.items, expected.items);

    let live = editor.get(url("/events?since=0")).send().await.unwrap();
    let received = read_events(live, "flushed zstd sse", |envelope| {
        if matches!(envelope.event, Event::Hello { .. }) {
            store.publish_live(Event::Setting {
                key: "zstd_live".to_owned(),
                value: serde_json::Value::Bool(true),
            });
        }
        matches!(&envelope.event, Event::Setting { key, .. } if key == "zstd_live")
    })
    .await;
    assert!(received.len() >= 42);
    assert_sse_encoding_follows_the_request(&wire, &url("/events?since=0")).await;
}

async fn assert_sse_encoding_follows_the_request(wire: &reqwest::Client, url: &str) {
    let compressed = wire
        .get(url)
        .header("accept-encoding", "zstd")
        .send()
        .await
        .unwrap();
    assert_eq!(compressed.headers()["content-encoding"], "zstd");
    let plain = wire.get(url).send().await.unwrap();
    assert!(plain.headers().get("content-encoding").is_none());
}

const EDITOR_ANSWER_BYTES: usize = 32 * 1024 * 1024;

fn largest_config() -> EngineConfig {
    let mut config = EngineConfig::new(EngineId::Claude);
    config
        .options
        .insert("note".to_owned(), serde_json::Value::String(String::new()));
    let room = forge_store::MAX_CONFIG_BYTES - serde_json::to_vec(&config).unwrap().len();
    config.options.insert(
        "note".to_owned(),
        serde_json::Value::String("o".repeat(room)),
    );
    config
}

async fn fill_settings(store: &Store) {
    let mut chunk = 1024 * 1024;
    let mut index = 0;
    while chunk > 0 {
        let saved = store
            .set_setting(
                format!("filler_{index}"),
                serde_json::Value::String("s".repeat(chunk)),
            )
            .await;
        index += 1;
        if saved.is_err() {
            chunk /= 2;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_starting_state_fits_the_editor_with_every_collection_full() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "full").await;
    let existing = store.state().await.unwrap().projects.len();
    let projects =
        futures::future::try_join_all((existing..forge_store::MAX_LIVE_PROJECTS).map(|index| {
            store.create_project(CreateProject {
                id: ProjectId::new(),
                path: format!(
                    "/{index:p>width$}",
                    width = forge_store::MAX_PROJECT_PATH_BYTES - 1
                ),
                name: Some("n".repeat(forge_store::MAX_PROJECT_NAME_BYTES)),
            })
        }))
        .await
        .unwrap();
    fill_settings(&store).await;
    let config = largest_config();
    let threads = futures::future::try_join_all((0..400).map(|_| {
        store.create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: projects[0].id.clone(),
            config: config.clone(),
            title: Some("t".repeat(forge_store::MAX_TITLE_BYTES)),
            parent_thread_id: None,
            spawned_by: None,
        })
    }))
    .await
    .unwrap();
    futures::future::try_join_all(threads.iter().map(|thread| {
        store.upsert_run(artisan_api::Run {
            config: Some(config.clone()),
            id: artisan_api::RunId::new(),
            thread_id: thread.id.clone(),
            engine: EngineId::Claude,
            model: config.model.clone(),
            state: artisan_api::RunState::Running,
            usage: artisan_api::Usage::default(),
            session_id: Some(artisan_api::RunId::new().to_string()),
            seq: 0,
            input_cutoff: 0,
            started_at: 0,
            continuation: None,
            seat: artisan_api::Seat::Primary,
        })
    }))
    .await
    .unwrap();

    let body = editor
        .http()
        .get(editor.url("/state"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(
        body.len() <= EDITOR_ANSWER_BYTES,
        "the starting state is {} bytes; the Editor reads at most {EDITOR_ANSWER_BYTES}",
        body.len()
    );
    let state: State = serde_json::from_slice(&body).unwrap();
    assert_eq!(state.projects.len(), forge_store::MAX_LIVE_PROJECTS);
    assert!(
        state
            .runs
            .iter()
            .filter(|run| matches!(run.state, artisan_api::RunState::Running))
            .count()
            >= 400,
        "every live run is in the starting state"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn event_data_leaves_before_the_editor_acknowledges_the_headers() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use socket2::SockRef;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut editor = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (socket, peer) = listener.accept().await.unwrap();
    let handshakes = handshakes::Handshakes::new(1, 1);
    let mut connection = admit(socket, peer, Origin::Direct, &handshakes)
        .await
        .unwrap();
    SockRef::from(&editor).set_tcp_quickack(false).unwrap();
    let socket = &mut connection.socket;
    SockRef::from(&*socket).set_tcp_notsent_lowat(1).unwrap();
    let headers = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
    let hello = b"data: {\"type\":\"hello\",\"head\":0,\"protocol\":1,\"forge_version\":\"development\",\"heartbeat_ms\":15000}\n\n";
    socket.write_all(headers).await.unwrap();
    socket.write_all(hello).await.unwrap();
    let mut readiness = [PollFd::new(socket, PollFlags::OUT)];
    poll(&mut readiness, Some(&Timespec::default())).unwrap();
    assert!(
        readiness[0].revents().contains(PollFlags::OUT),
        "the first event is still waiting in the server's unsent queue"
    );
    let expected = [headers.as_slice(), hello.as_slice()].concat();
    let mut received = vec![0; expected.len()];
    tokio::time::timeout(Duration::from_secs(5), editor.read_exact(&mut received))
        .await
        .expect("the editor never received the complete event")
        .unwrap();
    assert_eq!(received, expected, "the editor received a corrupted event");
}

#[tokio::test(start_paused = true)]
async fn a_client_that_never_finishes_tls_is_dropped_and_frees_its_slot() {
    let identity = Identities::generate("artisan-forge").unwrap();
    let acceptor =
        tokio_rustls::TlsAcceptor::from(Arc::new(tls::server_config(&identity).unwrap()));
    let handshakes = handshakes::Handshakes::new(1, 1);
    let peer: SocketAddr = "192.0.2.7:50000".parse().unwrap();
    let (_silent_client, socket) = tokio::io::duplex(4096);
    let dir = tempfile::tempdir().unwrap();
    let connection = serve_connection(
        socket,
        peer,
        acceptor,
        handshakes.admit(peer.ip()).unwrap(),
        axum::Router::new(),
        Store::open(dir.path()).unwrap(),
        CancellationToken::new(),
    );
    tokio::time::timeout(Duration::from_secs(600), connection)
        .await
        .expect("a silent client held its TLS handshake open forever");
    handshakes.admit(peer.ip()).unwrap();
}

struct Served {
    _dir: tempfile::TempDir,
    store: Store,
    handshakes: handshakes::Handshakes,
    peer: SocketAddr,
    device: Identity,
    connection: tokio::task::JoinHandle<()>,
}

impl Served {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        Self {
            _dir: dir,
            store,
            handshakes: handshakes::Handshakes::new(1, 1),
            peer: "192.0.2.7:50000".parse().unwrap(),
            device: Identity::generate("artisan-editor").unwrap(),
            connection: tokio::spawn(async {}),
        }
    }

    async fn pair(&self) {
        self.store
            .add_device(
                "editor".to_owned(),
                forge_store::DeviceCertificate::from_der(
                    self.device.certificate_der().unwrap().as_ref(),
                ),
            )
            .await
            .unwrap();
    }

    async fn connect(&mut self) -> tokio_rustls::client::TlsStream<tokio::io::DuplexStream> {
        use tokio_rustls::rustls::pki_types::ServerName;
        let forge = Identities::generate("artisan-forge").unwrap();
        let acceptor =
            tokio_rustls::TlsAcceptor::from(Arc::new(tls::server_config(&forge).unwrap()));
        let (client, socket) = tokio::io::duplex(64 * 1024);
        self.connection = tokio::spawn(serve_connection(
            socket,
            self.peer,
            acceptor,
            self.handshakes.admit(self.peer.ip()).unwrap(),
            axum::Router::new(),
            self.store.clone(),
            CancellationToken::new(),
        ));
        let fingerprint = tls::fingerprint(forge.classical.certificate_der().unwrap().as_ref());
        let mut config = tls::client_config(&self.device, &fingerprint).unwrap();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from("localhost").unwrap(), client)
            .await
            .unwrap()
    }

    async fn ends(self) -> handshakes::Handshakes {
        tokio::time::timeout(Duration::from_secs(600), self.connection)
            .await
            .expect("Forge kept the connection open forever")
            .unwrap();
        self.handshakes
    }
}

async fn answered(stream: &mut tokio_rustls::client::TlsStream<tokio::io::DuplexStream>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    stream
        .write_all(b"GET /nothing HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        let mut byte = [0_u8; 1];
        stream.read_exact(&mut byte).await.unwrap();
        answer.extend_from_slice(&byte);
    }
    assert!(answer.starts_with(b"HTTP/1.1 404"));
}

#[tokio::test(start_paused = true)]
async fn an_unpaired_device_is_disconnected_and_frees_its_slot_unless_it_pairs() {
    let mut served = Served::new();
    let mut stream = served.connect().await;
    answered(&mut stream).await;
    assert!(
        served.handshakes.admit(served.peer.ip()).is_err(),
        "an unpaired connection gave up its slot once its handshake finished"
    );
    let handshakes = served.ends().await;
    handshakes.admit("192.0.2.7".parse().unwrap()).unwrap();
}

#[tokio::test]
async fn a_device_that_pairs_meanwhile_keeps_its_connection() {
    let mut served = Served::new();
    let mut stream = served.connect().await;
    answered(&mut stream).await;
    served.pair().await;
    tokio::time::pause();
    tokio::time::sleep(UNPAIRED_LIFETIME / 2).await;
    answered(&mut stream).await;
    tokio::time::sleep(UNPAIRED_LIFETIME / 2 + Duration::from_secs(1)).await;
    answered(&mut stream).await;
    served.handshakes.admit(served.peer.ip()).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_paired_device_that_stalls_inside_its_request_headers_is_disconnected() {
    use tokio::io::AsyncWriteExt as _;
    let mut served = Served::new();
    served.pair().await;
    let mut stream = served.connect().await;
    answered(&mut stream).await;
    served.handshakes.admit(served.peer.ip()).unwrap();
    stream
        .write_all(b"GET /nothing HTTP/1.1\r\nHost: loc")
        .await
        .unwrap();
    served.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn connections_beyond_the_handshake_bound_are_refused() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let (_dir, address, _store) = forge().await;
    let mut connections = Vec::new();
    for _ in 0..=handshakes::PER_PEER {
        connections.push(tokio::net::TcpStream::connect(address).await.unwrap());
    }
    let reads = connections.iter_mut().map(|connection| {
        Box::pin(async move {
            let mut byte = [0_u8; 1];
            connection.read(&mut byte).await
        })
    });
    let (read, _, still_waiting) =
        tokio::time::timeout(Duration::from_secs(5), futures::future::select_all(reads))
            .await
            .expect(
                "one connection past the bound is refused instead of waiting for a handshake slot",
            );
    assert!(
        matches!(read, Ok(0) | Err(_)),
        "a refused connection is closed: {read:?}"
    );
    drop(still_waiting);
    let mut answered = 0;
    for connection in &mut connections {
        let mut reply = [0_u8; 64];
        let served = connection.write_all(b"not a TLS hello\r\n").await.is_ok()
            && matches!(
                tokio::time::timeout(Duration::from_secs(5), connection.read(&mut reply)).await,
                Ok(Ok(read)) if read > 0
            );
        answered += usize::from(served);
    }
    assert_eq!(
        answered,
        handshakes::PER_PEER,
        "every connection within the bound is still served, and only the one past it is refused"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unpaired_client_cannot_make_forge_read_a_large_pairing_request() {
    let (_dir, address, store) = forge().await;
    let invite = invite(&store).await.unwrap();
    let stranger = device(&invite.forge_certificate, address);
    let oversized = PairRequest {
        code: invite.code.clone(),
        device_name: "x".repeat(64 * 1024),
    };
    let refused = stranger
        .http
        .post(stranger.url("/pair"))
        .json(&oversized)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 413);
    let pair = PairRequest {
        code: invite.code,
        device_name: "laptop".into(),
    };
    let paired = stranger
        .http
        .post(stranger.url("/pair"))
        .json(&pair)
        .send()
        .await
        .unwrap();
    assert_eq!(
        paired.status(),
        200,
        "the refused request did not spend the code"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn private_images_are_never_stored_by_shared_caches() {
    let (_dir, address, store) = forge().await;
    let invite = invite(&store).await.unwrap();
    let editor = device(&invite.forge_certificate, address);
    let pair = PairRequest {
        code: invite.code,
        device_name: "images".into(),
    };
    let paired = editor
        .http
        .post(editor.url("/pair"))
        .json(&pair)
        .send()
        .await
        .unwrap();
    assert!(paired.status().is_success());
    let blob: artisan_api::BlobRef = editor
        .http
        .put(editor.url("/blobs"))
        .body(
            webp::Encoder::from_rgb(&[7, 7, 7], 1, 1)
                .encode_lossless()
                .to_vec(),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let image = editor
        .http
        .get(editor.url(&format!("/blobs/{}", blob.hash)))
        .send()
        .await
        .unwrap();
    assert_eq!(image.status(), 200);
    let cache = image.headers()["cache-control"].to_str().unwrap();
    let directives: Vec<&str> = cache.split(',').map(str::trim).collect();
    assert!(
        directives.contains(&"private") && directives.contains(&"no-store"),
        "a shared cache may keep the user's image: {cache}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn images_asked_for_at_an_edge_come_back_display_sized() {
    let (dir, address, store) = forge().await;
    let editor = paired(&store, address, "display sizes").await;
    let lossless = |width: u32, height: u32| {
        let pixels = vec![90; usize::try_from(width * height * 3).unwrap()];
        webp::Encoder::from_rgb(&pixels, width, height)
            .encode_lossless()
            .to_vec()
    };
    let size = |bytes: &[u8]| {
        let image = webp::Decoder::new(bytes).decode().expect("a WebP image");
        (image.width(), image.height())
    };
    let blob: artisan_api::BlobRef = editor
        .http
        .put(editor.url("/blobs"))
        .body(lossless(3000, 1500))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let blob_url = editor.url(&format!("/blobs/{}", blob.hash));
    let fitted = editor
        .http
        .get(&blob_url)
        .query(&[("edge", "700")])
        .send()
        .await
        .unwrap();
    assert_eq!(fitted.status(), 200);
    assert_eq!(fitted.headers()["content-type"], "image/webp");
    assert_eq!(size(&fitted.bytes().await.unwrap()), (768, 384));
    let original = editor.http.get(&blob_url).send().await.unwrap();
    assert_eq!(size(&original.bytes().await.unwrap()), (3000, 1500));

    let project_dir = dir.path().join("display-sized-project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let small = lossless(200, 100);
    std::fs::write(project_dir.join("large.webp"), lossless(1600, 3200)).unwrap();
    std::fs::write(project_dir.join("small.webp"), &small).unwrap();
    let endpoint = editor.resource_endpoint(&project_dir).await;
    let resource = |path: &'static str, edge: Option<&'static str>| {
        let mut request = editor.http.get(&endpoint).query(&[("path", path)]);
        if let Some(edge) = edge {
            request = request.query(&[("edge", edge)]);
        }
        async move {
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), 200, "{path} at {edge:?}");
            response.bytes().await.unwrap()
        }
    };
    assert_eq!(
        size(&resource("large.webp", Some("1000")).await),
        (512, 1024)
    );
    assert_eq!(size(&resource("large.webp", None).await), (1600, 3200));
    assert_eq!(&resource("small.webp", Some("1000")).await[..], &small[..]);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_late_bind_leaves_pending_inputs_and_releases_startup_owners() {
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("forge");
    let store = Store::open(&data).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: directory.path().display().to_string(),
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
    let input = SendMessage {
        id: ItemId::new(),
        text: "must stay pending".into(),
        images: Vec::new(),
        config: None,
        draft: None,
        steer: artisan_api::Steer::Queue,
    };
    let input_id = input.id.clone();
    store
        .send_message(thread.id.clone(), input, forge_store::Acceptance::default())
        .await
        .unwrap();
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let marker = Arc::new(());
    let owner = Arc::downgrade(&marker);
    let harness_for: forge_runs::HarnessFor = Arc::new(move |engine| {
        let _: &Arc<()> = &marker;
        forge_engines::harness(engine)
    });
    let result = start_with_harness(
        ServeConfig {
            data_dir: data.clone(),
            listen: occupied.local_addr().unwrap().into(),
        },
        harness_for,
        forge_store::Environment::system(),
    )
    .await;
    assert!(
        result.is_err(),
        "the occupied listener rejects this controller"
    );
    test_support::wait::eventually(
        "a failed startup to release the Hub's dispatcher and status owners",
        test_support::wait::LIVENESS,
        || async { owner.upgrade().is_none() },
    )
    .await;
    assert!(
        store.state().await.unwrap().runs.is_empty(),
        "a failed bind must not claim pending inputs"
    );
    assert_eq!(
        store.item(&input_id).await.unwrap().unwrap().status,
        artisan_api::Status::Running
    );
    test_support::wait::eventually(
        "a failed startup to release its temporary instance lock",
        test_support::wait::LIVENESS,
        || async { lock_data_dir(&data).is_ok() },
    )
    .await;
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_refresh_starts_codex_while_claude_probe_is_still_waiting() {
    use std::os::unix::fs::PermissionsExt as _;
    struct ReleaseOnDrop(PathBuf);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            std::fs::write(&self.0, "").unwrap();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("forge");
    let install = |engine: &str, script: &str| {
        let root = data.join("engines").join(engine);
        let version = root.join("versions/1.0.0");
        std::fs::create_dir_all(&version).unwrap();
        let binary = version.join(if engine == "codex" {
            "vendor/x86_64-unknown-linux-musl/bin/codex"
        } else {
            engine
        });
        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.join("current"), "1.0.0").unwrap();
        binary
    };
    let claude = install(
        "claude",
        "#!/bin/sh\n: > \"$0.started\"\nwhile [ ! -e \"$0.release\" ]; do sleep 0.02; done\nprintf '{\"loggedIn\":false}'\n",
    );
    let codex = install(
        "codex",
        "#!/bin/sh\n: > \"$0.started\"\nprintf 'not logged in\\n'\n",
    );
    let marker = |binary: &Path, suffix: &str| {
        let mut path = binary.as_os_str().to_os_string();
        path.push(suffix);
        PathBuf::from(path)
    };
    let release = ReleaseOnDrop(marker(&claude, ".release"));
    let server = start(ServeConfig {
        data_dir: data,
        listen: "127.0.0.1:0".parse().unwrap(),
    })
    .await
    .unwrap();
    test_support::wait::eventually(
        "ChatGPT's startup refresh to begin while slow Claude is still probing",
        test_support::wait::LIVENESS,
        || async { marker(&claude, ".started").exists() && marker(&codex, ".started").exists() },
    )
    .await;
    drop(release);
    drop(server);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_usage_refresh_finishes_after_the_editor_stops_waiting() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("forge");
    let root = data.join("engines/claude");
    let binary = root
        .join("versions/1.0.0")
        .join(forge_engines::host_entry(EngineId::Claude).unwrap());
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(
        &binary,
        r#"#!/bin/sh
case "$*" in
 "auth status") printf '{"loggedIn":true,"email":"a@example.test","subscriptionType":"pro"}\n' ;;
 "-p /usage"*)
  used=94
  if [ -e "$0.slow" ]; then
   : > "$0.started"
   while [ ! -e "$0.release" ]; do sleep 0.02; done
   used=2
  fi
  printf '{"result":"Current week (all models): %s%% used"}\n' "$used" ;;
 *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(root.join("current"), "1.0.0").unwrap();
    let marker = |suffix: &str| binary.with_extension(suffix);
    let server = start(ServeConfig {
        data_dir: data,
        listen: "127.0.0.1:0".parse().unwrap(),
    })
    .await
    .unwrap();
    let address = server.local_addr().unwrap();
    let store = server.store().clone();
    let engines = server.hub.engines().clone();
    let stop = CancellationToken::new();
    let serving = tokio::spawn(server.run_until(stop.clone().cancelled_owned()));
    let used = || {
        engines
            .status(EngineId::Claude)
            .usage
            .map(|usage| usage.windows[0].used_percent)
    };
    test_support::wait::eventually(
        "the first usage reading",
        test_support::wait::LIVENESS,
        || std::future::ready(used() == Some(94.0)),
    )
    .await;
    let editor = paired(&store, address, "usage-test").await;
    std::fs::write(marker("slow"), "").unwrap();

    let url = editor.url("/engines/claude/commands");
    let request = editor
        .http
        .post(url)
        .json(&artisan_api::EngineCommand::Refresh {});
    let waiting = tokio::spawn(request.send());
    test_support::wait::eventually(
        "the slow usage reading to start",
        test_support::wait::LIVENESS,
        || std::future::ready(marker("started").exists()),
    )
    .await;
    waiting.abort();
    assert!(waiting.await.unwrap_err().is_cancelled());
    drop(editor);
    std::fs::write(marker("release"), "").unwrap();

    test_support::wait::eventually(
        "the abandoned refresh to publish its reading",
        test_support::wait::LIVENESS,
        || std::future::ready(used() == Some(2.0)),
    )
    .await;
    stop.cancel();
    serving.await.unwrap();
}

async fn stored<T, F: Future<Output = Option<T>>>(
    what: &str,
    store: &Store,
    mut found: impl FnMut() -> F,
) -> T {
    let mut changes = store.subscribe();
    let waiting = async {
        loop {
            if let Some(value) = found().await {
                return value;
            }
            match changes.recv().await {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("the store closed while waiting for {what}")
                }
            }
        }
    };
    tokio::time::timeout(test_support::wait::LIVENESS, waiting)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

struct McpScripted;

async fn mcp(
    http: &reqwest::Client,
    url: &str,
    method: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    let reply: serde_json::Value = http
        .post(url)
        .header("accept", "application/json, text/event-stream")
        .json(&serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    reply["result"].clone()
}

fn ids(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter(|span| span.len() == 36 && span.matches('-').count() == 4)
        .map(str::to_owned)
        .collect()
}

async fn tool(
    http: &reqwest::Client,
    url: &str,
    name: &str,
    arguments: serde_json::Value,
) -> String {
    let result = mcp(
        http,
        url,
        "tools/call",
        serde_json::json!({ "name": name, "arguments": arguments }),
    )
    .await;
    assert_eq!(result["isError"], false, "{name} failed: {result}");
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

impl forge_engines::Harness for McpScripted {
    fn run(
        &self,
        turn: forge_engines::Turn,
        io: forge_engines::RunIo,
    ) -> futures::future::BoxFuture<'static, forge_engines::Outcome> {
        Box::pin(async move {
            use forge_engines::EngineEvent;
            io.emit(EngineEvent::InputAccepted {
                id: turn.input.id.clone(),
            })
            .await;
            let answer = if turn.engine == EngineId::Codex {
                format!("child heard: {}", turn.input.text)
            } else if turn.input.text == "recall" {
                let url = turn
                    .launch
                    .gateway_mcp
                    .iter()
                    .find(|(name, _)| name == "artisan")
                    .map(|(_, url)| url.clone())
                    .expect("a Claude thread is launched with the Artisan MCP");
                let http = reqwest::Client::new();
                let hello = mcp(
                    &http,
                    &url,
                    "initialize",
                    serde_json::json!({ "protocolVersion": "2025-06-18" }),
                )
                .await;
                assert_eq!(hello["serverInfo"]["name"], "artisan");
                io.emit(EngineEvent::Item {
                    key: "search".to_owned(),
                    parent: None,
                    status: artisan_api::Status::Done,
                    kind: artisan_api::ItemKind::Tool {
                        tool: artisan_api::ToolKind::Mcp {
                            server: "artisan".into(),
                            tool: "threads_search".into(),
                            input: Some(r#"{"query":"zebra-42"}"#.into()),
                        },
                        title: None,
                        output: None,
                        exit_code: None,
                        approval: None,
                    },
                })
                .await;
                let found = tool(
                    &http,
                    &url,
                    "threads_search",
                    serde_json::json!({ "query": "zebra-42" }),
                )
                .await;
                let spawned = tool(
                    &http,
                    &url,
                    "agent_spawn",
                    serde_json::json!({ "host": "here", "task": "echo", "prompt": "say hi", "harness": "codex" }),
                )
                .await;
                let waited = tool(
                    &http,
                    &url,
                    "agent_wait",
                    serde_json::json!({ "agents": ids(&spawned), "timeout_seconds": 20 }),
                )
                .await;
                format!("FOUND {found}\nWAITED {waited}")
            } else if turn.input.text == "background" {
                let url = turn
                    .launch
                    .gateway_mcp
                    .iter()
                    .find(|(name, _)| name == "artisan")
                    .map(|(_, url)| url.clone())
                    .unwrap();
                tool(
                    &reqwest::Client::new(),
                    &url,
                    "agent_spawn",
                    serde_json::json!({ "host": "here", "task": "echo later", "prompt": "later", "harness": "codex", "background": true }),
                )
                .await
            } else {
                format!("noted: {}", turn.input.text)
            };
            io.emit(EngineEvent::Item {
                key: "reply".to_owned(),
                parent: None,
                status: artisan_api::Status::Done,
                kind: artisan_api::ItemKind::AssistantMessage {
                    text: answer.into(),
                    phase: artisan_api::Phase::Final,
                },
            })
            .await;
            forge_engines::Outcome::done()
        })
    }
}

#[derive(Default)]
struct CachedCodexServer {
    addresses: Arc<std::sync::Mutex<std::collections::HashMap<ThreadId, String>>>,
}

async fn raw_mcp_call(url: &str, name: &str) -> serde_json::Value {
    let answer = reqwest::Client::new()
        .post(url)
        .header("accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": { "query": "anything" } },
        }))
        .send()
        .await
        .unwrap();
    let status = answer.status().as_u16();
    let body = answer.text().await.unwrap();
    serde_json::from_str(&body)
        .unwrap_or_else(|_| serde_json::json!({ "status": status, "body": body }))
}

impl forge_engines::Harness for CachedCodexServer {
    fn run(
        &self,
        turn: forge_engines::Turn,
        io: forge_engines::RunIo,
    ) -> futures::future::BoxFuture<'static, forge_engines::Outcome> {
        let launched = turn
            .launch
            .gateway_mcp
            .iter()
            .find(|(name, _)| name == "artisan")
            .map(|(_, url)| url.clone())
            .expect("a ChatGPT thread is launched with the Artisan MCP");
        let url = self
            .addresses
            .lock()
            .unwrap()
            .entry(turn.thread_id.clone())
            .or_insert(launched)
            .clone();
        Box::pin(async move {
            use forge_engines::EngineEvent;
            io.emit(EngineEvent::InputAccepted {
                id: turn.input.id.clone(),
            })
            .await;
            io.emit(EngineEvent::Session {
                id: format!("codex-{}", turn.thread_id),
            })
            .await;
            let reply = raw_mcp_call(&url, "threads_search").await;
            io.emit(EngineEvent::Item {
                key: "reply".to_owned(),
                parent: None,
                status: artisan_api::Status::Done,
                kind: artisan_api::ItemKind::AssistantMessage {
                    text: serde_json::json!({ "turn": turn.input.text, "reply": reply })
                        .to_string()
                        .into(),
                    phase: artisan_api::Phase::Final,
                },
            })
            .await;
            forge_engines::Outcome::done()
        })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_server_that_keeps_its_first_gateway_address_reaches_artisan_on_every_turn() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("forge");
    let root = data.join("engines").join(EngineId::Codex.to_string());
    let binary = root
        .join("versions/1.0.0")
        .join(forge_engines::host_entry(EngineId::Codex).unwrap());
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, "").unwrap();
    std::fs::write(root.join("current"), "1.0.0").unwrap();
    let codex = Arc::new(CachedCodexServer::default());
    let addresses = Arc::clone(&codex.addresses);
    let harness: Arc<dyn forge_engines::Harness> = codex;
    let (hub, store, project, stop, serving) = project_with_harness(&data, harness).await;
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id.clone(),
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    let turn = |text: &str| {
        let (hub, store, thread) = (hub.clone(), store.clone(), thread.id.clone());
        let message = SendMessage {
            draft: None,
            steer: artisan_api::Steer::Queue,
            id: ItemId::new(),
            text: text.to_owned(),
            images: Vec::new(),
            config: None,
        };
        async move {
            let before = store.last_reply(&thread).await.unwrap();
            hub.send_message(&thread, message).await.unwrap();
            let reply = stored("the turn's reply", &store, || async {
                store
                    .last_reply(&thread)
                    .await
                    .unwrap()
                    .filter(|reply| Some(reply) != before.as_ref())
            })
            .await;
            test_support::wait::eventually("the turn to end", test_support::wait::LIVENESS, || {
                std::future::ready(!hub.is_live(&thread))
            })
            .await;
            serde_json::from_str::<serde_json::Value>(&reply).unwrap()["reply"].clone()
        }
    };

    let first = turn("first").await;
    assert!(first["result"].is_object(), "{first}");
    let cached = addresses.lock().unwrap()[&thread.id].clone();
    let between = raw_mcp_call(&cached, "threads_search").await;
    assert_eq!(between["error"]["code"], -32001, "{between}");
    assert!(
        between["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("no live run")),
        "{between}"
    );
    let second = turn("second").await;

    assert!(
        second["result"].is_object(),
        "the second turn's call on the cached address reaches Artisan: {second}"
    );
    stop.cancel();
    tokio::time::timeout(test_support::wait::LIVENESS, serving)
        .await
        .expect("the cached gateway server drains its connections")
        .expect("the cached gateway server shuts down cleanly");
}

#[tokio::test(flavor = "multi_thread")]
#[expect(clippy::too_many_lines, reason = "one scenario walked step by step")]
async fn a_thread_recalls_another_thread_and_runs_a_codex_agent_over_the_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("forge");
    for engine in [EngineId::Claude, EngineId::Codex] {
        let root = data.join("engines").join(engine.to_string());
        let binary = root
            .join("versions/1.0.0")
            .join(forge_engines::host_entry(engine).unwrap());
        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, "").unwrap();
        std::fs::write(root.join("current"), "1.0.0").unwrap();
    }
    let harness: Arc<dyn forge_engines::Harness> = Arc::new(McpScripted);
    let (hub, store, project, stop, serving) = project_with_harness(&data, harness).await;

    let new_thread = || CreateThread {
        id: ThreadId::new(),
        project_id: project.id.clone(),
        config: EngineConfig::new(EngineId::Claude),
        title: None,
        parent_thread_id: None,
        spawned_by: None,
    };
    let send = |text: &str| SendMessage {
        draft: None,
        steer: artisan_api::Steer::Queue,
        id: ItemId::new(),
        text: text.to_owned(),
        images: Vec::new(),
        config: None,
    };
    let replied = |thread: ThreadId| {
        let store = store.clone();
        async move {
            stored("the thread's reply", &store, || async {
                store.last_reply(&thread).await.unwrap()
            })
            .await
        }
    };

    let earlier = store.create_thread(new_thread()).await.unwrap();
    hub.send_message(&earlier.id, send("The deploy key lives at secret/zebra-42"))
        .await
        .unwrap();
    replied(earlier.id.clone()).await;

    let asking = store.create_thread(new_thread()).await.unwrap();
    hub.send_message(&asking.id, send("recall")).await.unwrap();
    let reply = replied(asking.id.clone()).await;

    let (found, waited) = reply.split_once("\nWAITED ").unwrap();
    assert!(
        found.contains("zebra-42"),
        "search shows the match: {found}"
    );
    assert!(
        found.contains(earlier.id.as_str()),
        "search identifies the owning thread: {found}"
    );
    let hits = ids(found);
    assert!(!hits.is_empty(), "each hit names its item: {found}");
    for hit in hits {
        assert_eq!(
            store
                .item(&ItemId::from(hit))
                .await
                .unwrap()
                .unwrap()
                .thread_id,
            earlier.id,
            "search finds the earlier thread, not its own call: {found}"
        );
    }
    assert!(
        waited.contains("child heard: say hi"),
        "the ChatGPT agent's reply comes back: {waited}"
    );

    let items = store
        .transcript_page(
            &asking.id,
            None,
            artisan_api::ItemsQuery {
                before: None,
                after: None,
                limit: Some(50),
            },
        )
        .await
        .unwrap()
        .items;
    let (engine, child) = items
        .iter()
        .find_map(|item| {
            if let artisan_api::ItemKind::Agent { engine, thread, .. } = &item.kind {
                Some((*engine, thread.clone()))
            } else {
                None
            }
        })
        .expect("the parent shows the agent");
    assert_eq!(engine, Some(EngineId::Codex), "with its harness");
    let child = child.expect("and opens its own thread");
    assert_eq!(
        store.thread(&child).await.unwrap().unwrap().config.engine,
        EngineId::Codex
    );
    assert_eq!(
        store.last_reply(&child).await.unwrap().as_deref(),
        Some("child heard: say hi"),
        "the agent starts from its prompt alone"
    );

    let background = store.create_thread(new_thread()).await.unwrap();
    hub.send_message(&background.id, send("background"))
        .await
        .unwrap();
    let report = stored("the agent's result", &store, || async {
        let items = store
            .transcript_page(
                &background.id,
                None,
                artisan_api::ItemsQuery {
                    before: None,
                    after: None,
                    limit: Some(50),
                },
            )
            .await
            .unwrap()
            .items;
        items.into_iter().find_map(|item| {
            if let artisan_api::ItemKind::UserMessage {
                text,
                from_agent: Some(agent),
                ..
            } = item.kind
            {
                Some((text, agent))
            } else {
                None
            }
        })
    })
    .await;

    assert!(
        report.0.inline().unwrap().contains("child heard: later"),
        "{:?}",
        report.0
    );
    assert!(matches!(
        store.item(&report.1).await.unwrap().unwrap().kind,
        artisan_api::ItemKind::Agent {
            engine: Some(EngineId::Codex),
            ..
        }
    ));
    stop.cancel();
    tokio::time::timeout(test_support::wait::LIVENESS, serving)
        .await
        .expect("the gateway server drains its connections")
        .expect("the gateway server shuts down cleanly");
}

async fn titled(store: &Store, title: &str) {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
            name: None,
        })
        .await
        .unwrap();
    store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: Some(title.into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn forge_rolls_back_a_newer_database_and_tells_editors_until_one_dismisses_it() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("forge");
    titled(&Store::open(&data).unwrap(), "Before the upgrade").await;
    let database = data.join("forge.sqlite3");
    let backup = data.join(format!("forge.sqlite3.schema-{}", Store::schema_version()));
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(include_str!("back_up.sql"), [backup.to_str().unwrap()])
        .unwrap();
    titled(&Store::open(&data).unwrap(), "After the upgrade").await;
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute_batch(include_str!("stamp_newer.sql"))
        .unwrap();

    let server = start(ServeConfig {
        data_dir: data.clone(),
        listen: "127.0.0.1:0".parse().unwrap(),
    })
    .await
    .unwrap();
    let address = server.local_addr().unwrap();
    let store = server.store().clone();
    tokio::spawn(server.run());
    let editor = paired(&store, address, "laptop").await;
    let state = || async {
        editor
            .http
            .get(editor.url("/state"))
            .send()
            .await
            .unwrap()
            .json::<State>()
            .await
            .unwrap()
    };

    let before = state().await;
    let titles: Vec<_> = before
        .threads
        .iter()
        .filter_map(|thread| thread.title.as_deref())
        .collect();
    assert_eq!(titles, ["Before the upgrade"]);
    let rollback = before
        .database_rollback
        .expect("the Editor is told the database went back");
    assert_eq!(rollback.found, 1000);
    assert_eq!(
        rollback.restored,
        u32::try_from(Store::schema_version()).unwrap()
    );
    assert!(Path::new(&rollback.set_aside).is_file());

    let dismissed = editor
        .http
        .delete(editor.url("/database-rollback"))
        .send()
        .await
        .unwrap();
    assert_eq!(dismissed.status(), 204);
    assert_eq!(state().await.database_rollback, None);
}

fn finished_run(
    thread_id: &ThreadId,
    outcome: artisan_api::RunOutcome,
    session_id: &str,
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
            error: (outcome == artisan_api::RunOutcome::Failed).then(|| "failed".into()),
            ended_at: 200,
        },
        usage: artisan_api::Usage {
            context_used,
            context_window: context_used.map(|_| 200_000),
            ..artisan_api::Usage::default()
        },
        session_id: Some(session_id.into()),
        seq: 0,
        started_at: 100,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

async fn get_json<T: serde::de::DeserializeOwned>(editor: &Device, path: &str) -> T {
    editor
        .http
        .get(editor.url(path))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn add_prompt(store: &Store, thread_id: &ThreadId, text: &str) {
    store
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: thread_id.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: artisan_api::Status::Done,
            kind: artisan_api::ItemKind::UserMessage {
                text: text.into(),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: None,
            },
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn approval_required_hosts_remain_readable_by_legacy_editors() {
    use artisan_api::desktop::Support;
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "desktop-compatibility").await;
    let aware: State = get_json(&editor, "/state?compact=true&desktop_approval=true").await;
    let legacy = match aware.desktop {
        Support::Windows | Support::Wayland => Support::Unsupported,
        Support::Mac | Support::MacSetupRequired | Support::Unsupported => aware.desktop,
        Support::Unreported => panic!("a live Forge must report a desktop capability"),
    };
    for route in [
        "/state",
        "/state?compact=true",
        "/state?desktop_approval=false",
    ] {
        let old: State = get_json(&editor, route).await;
        assert_eq!(old.desktop, legacy);
    }
}

async fn check_peer_projects(editor: &Device, compact: &State) {
    let legacy: artisan_api::PeerProjects =
        serde_json::from_value(serde_json::to_value(compact).unwrap()).unwrap();
    let selected: serde_json::Value =
        get_json(editor, "/state?compact=true&projects_only=true").await;
    assert_eq!(selected, serde_json::to_value(&legacy).unwrap());
    assert_eq!(
        serde_json::from_value::<artisan_api::PeerProjects>(selected).unwrap(),
        legacy
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn compact_queries_strip_done_runs_and_unused_run_fields_while_legacy_keeps_them() {
    use artisan_api::{ItemsPage, RunOutcome, ThreadsPage};

    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "compact-test").await;
    let project_dir = tempfile::tempdir().unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: project_dir.path().display().to_string(),
            name: Some("compact".into()),
        })
        .await
        .unwrap();
    let make_thread = |title: &str| CreateThread {
        id: ThreadId::new(),
        project_id: project.id.clone(),
        config: EngineConfig::new(EngineId::Claude),
        title: Some(title.into()),
        parent_thread_id: None,
        spawned_by: None,
    };
    let done_thread = store.create_thread(make_thread("Done")).await.unwrap();
    let failed_thread = store.create_thread(make_thread("Failed")).await.unwrap();
    let done_run = store
        .upsert_run(finished_run(
            &done_thread.id,
            RunOutcome::Done,
            "sess-done",
            Some(8_000),
        ))
        .await
        .unwrap();
    add_prompt(&store, &done_thread.id, "first prompt").await;
    add_prompt(&store, &done_thread.id, "second prompt").await;
    let failed_run = store
        .upsert_run(finished_run(
            &failed_thread.id,
            RunOutcome::Failed,
            "sess-failed",
            None,
        ))
        .await
        .unwrap();

    let compact_state: State = get_json(&editor, "/state?compact=true").await;
    check_peer_projects(&editor, &compact_state).await;
    assert!(!compact_state.runs.iter().any(|run| run.id == done_run.id));
    let kept = compact_state
        .runs
        .iter()
        .find(|run| run.id == failed_run.id)
        .expect("active/failed run stays in compact state");
    assert_eq!((&kept.session_id, &kept.config), (&None, &None));
    assert!(
        compact_state
            .engines
            .iter()
            .flat_map(|engine| engine.models.iter())
            .all(|model| model.evidence.is_empty())
    );

    let legacy_state: State = get_json(&editor, "/state").await;
    let legacy_done = legacy_state
        .runs
        .iter()
        .find(|run| run.id == done_run.id)
        .expect("legacy state still carries done runs");
    assert_eq!(legacy_done.session_id.as_deref(), Some("sess-done"));
    assert!(legacy_done.config.is_some());

    let compact_threads: ThreadsPage = get_json(&editor, "/threads?compact=true").await;
    assert!(!compact_threads.runs.iter().any(|run| run.id == done_run.id));
    let page_failed = compact_threads
        .runs
        .iter()
        .find(|run| run.id == failed_run.id)
        .expect("compact threads page keeps non-done runs");
    assert_eq!(
        (&page_failed.session_id, &page_failed.config),
        (&None, &None)
    );

    let compact_transcript: ItemsPage = get_json(
        &editor,
        &format!(
            "/threads/{}/transcript?compact=true&limit=1",
            done_thread.id
        ),
    )
    .await;
    assert!(compact_transcript.more);
    let transcript_run = compact_transcript
        .runs
        .iter()
        .find(|run| run.id == done_run.id)
        .expect("opening a thread supplies its latest done run");
    assert_eq!(
        (&transcript_run.session_id, &transcript_run.config),
        (&None, &None)
    );
    assert_eq!(transcript_run.usage.context_used, Some(8_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_editor_that_asks_for_rows_gets_commands_as_one_chain_and_others_still_get_items() {
    use artisan_api::{ItemKind, ItemsPage, PageRow, Phase, RowsPage, RunOutcome, ToolKind};

    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "rows-test").await;
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/rows".into(),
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
        .unwrap()
        .id;
    let run = store
        .upsert_run(finished_run(&thread, RunOutcome::Failed, "session", None))
        .await
        .unwrap();
    add_prompt(&store, &thread, "Run it twice").await;
    let command = || ItemKind::Tool {
        tool: ToolKind::Shell {
            command: "cargo test".into(),
            cwd: None,
            background: false,
            watch: false,
        },
        title: None,
        output: Some(artisan_api::Output::from_text("ok")),
        exit_code: Some(0),
        approval: None,
    };
    let reply = ItemKind::AssistantMessage {
        text: "Both passed.".into(),
        phase: Phase::Final,
    };
    let mut saved = Vec::new();
    for kind in [command(), command(), reply] {
        let item = store
            .upsert_item(forge_store::NewItem {
                id: ItemId::new(),
                thread_id: thread.clone(),
                run_id: Some(run.id.clone()),
                parent_id: None,
                native_id: None,
                status: artisan_api::Status::Done,
                kind,
            })
            .await
            .unwrap();
        saved.push(item);
    }

    let path = format!("/threads/{thread}/transcript?compact=true&limit=2");
    let page: RowsPage = get_json(&editor, &format!("{path}&rows=chains")).await;
    let [PageRow::Chain(chain), PageRow::Item(answer)] = page.rows.as_slice() else {
        panic!("one chain and the reply: {:?}", page.rows)
    };
    assert_eq!(
        (&chain.first_item, &chain.last_item),
        (&saved[0].id, &saved[1].id)
    );
    assert_eq!(chain.members, 2);
    assert_eq!(answer.as_ref(), &saved[2].for_transcript());
    assert!(page.more, "the prompt is on the page before");
    assert_eq!(
        (&page.runs[0].id, &page.runs[0].session_id),
        (&run.id, &None)
    );

    let work: RowsPage = get_json(&editor, &format!("/threads/{thread}/work?rows=items")).await;
    assert_eq!(work.rows.len(), 2);

    let items: ItemsPage = get_json(&editor, &path).await;
    assert_eq!(
        items.items,
        saved[1..],
        "without the parameter a page is what it always was"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn parameters_that_do_not_read_are_refused_with_a_typed_failure_on_every_route() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "query-test").await;
    for path in [
        "/threads/x/transcript?rows=bogus",
        "/threads/x/work?rows=",
        "/threads/x/transcript?rows=chains&rows=items",
        "/threads/x/transcript?limit=abc",
        "/state?compact=perhaps",
        "/events?since=yesterday",
    ] {
        let response = editor.http.get(editor.url(path)).send().await.unwrap();
        assert_eq!(
            response.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "{path}"
        );
        let refused: artisan_api::ApiError = response.json().await.unwrap();
        assert!(
            matches!(
                &refused.failure,
                artisan_api::Failure::Resource(artisan_api::ResourceFailure::InvalidQuery { detail })
                    if !detail.is_empty()
            ),
            "{path}: {refused:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notification_saved_in_a_reply_is_hidden_on_every_page_and_kept_in_the_item() {
    use artisan_api::{ItemKind, ItemsPage, PageRow, Phase, RowsPage, RunOutcome};

    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "notification-test").await;
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/notified".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Antigravity),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id;
    let run = store
        .upsert_run(artisan_api::Run {
            engine: EngineId::Antigravity,
            ..finished_run(&thread, RunOutcome::Done, "session", None)
        })
        .await
        .unwrap();
    let reply = |text: &str| ItemKind::AssistantMessage {
        text: text.into(),
        phase: Phase::Final,
    };
    let saved = store
        .upsert_item(forge_store::NewItem {
            id: ItemId::new(),
            thread_id: thread.clone(),
            run_id: Some(run.id),
            parent_id: None,
            native_id: None,
            status: artisan_api::Status::Done,
            kind: reply("user\nThe following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the system as important information to pay attention to.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-23T08:44:29Z content=Task finished\n</SYSTEM_MESSAGE>Clippy is clean."),
        })
        .await
        .unwrap();

    let path = format!("/threads/{thread}/transcript");
    let items: ItemsPage = get_json(&editor, &path).await;
    assert_eq!(items.items[0].kind, reply("Clippy is clean."));
    let rows: RowsPage = get_json(&editor, &format!("{path}?rows=chains")).await;
    let [PageRow::Item(shown)] = rows.rows.as_slice() else {
        panic!("one reply: {:?}", rows.rows)
    };
    assert_eq!(shown.kind, reply("Clippy is clean."));
    let whole: artisan_api::Item = get_json(&editor, &format!("/items/{}", saved.id)).await;
    assert_eq!(whole.kind, saved.kind);
}

#[test]
fn compact_model_lists_keep_the_selection_and_leave_the_full_catalog_intact() {
    let folder = tempfile::tempdir().unwrap();
    let mut status = Engines::new(folder.path()).status(EngineId::Codex);
    let models = ["a", "b", "c"].map(|id| artisan_api::Model {
        id: id.into(),
        name: format!("Model {id}"),
        efforts: vec!["high".into()],
        supports_images: true,
        context_window: Some(100_000),
        section: Some("Local".into()),
        ..artisan_api::Model::default()
    });
    status.models = Arc::from(models.clone());
    let clean = routes::compact_engine_status(status.clone(), None, false);
    assert!(Arc::ptr_eq(&status.models, &clean.models));

    for model in Arc::make_mut(&mut status.models) {
        model.evidence.sources.push(artisan_api::FieldSource {
            field: "id".into(),
            source: "codex.model/list".into(),
            observed_at: 20,
        });
    }
    status.default_model = Some("c".into());
    let compact = routes::compact_engine_status(status.clone(), Some("a"), true);
    assert!(compact.partial_models);
    assert_eq!(
        compact.models.as_ref(),
        &[models[0].clone(), models[2].clone()]
    );
    let all = routes::compact_engine_status(status.clone(), None, false);
    assert!(!all.partial_models);
    assert_eq!(all.models.as_ref(), &models);
    assert!(status.models.iter().all(|model| !model.evidence.is_empty()));
    status.default_model = None;
    let fallback = routes::compact_engine_status(status, Some("unknown"), true);
    assert_eq!(fallback.models.as_ref(), &models[..1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn compact_state_omits_commands_and_commands_route_supplies_them_on_demand() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "commands-test").await;

    let legacy: State = get_json(&editor, "/state").await;
    let legacy_claude = legacy
        .engines
        .iter()
        .find(|status| status.engine == EngineId::Claude)
        .expect("Claude is listed");
    assert!(
        !legacy_claude.commands.is_empty(),
        "legacy /state keeps built-in slash commands"
    );
    assert!(!legacy_claude.partial_commands);

    let compact: State = get_json(&editor, "/state?compact=true").await;
    let compact_claude = compact
        .engines
        .iter()
        .find(|status| status.engine == EngineId::Claude)
        .expect("Claude is listed in compact state");
    assert!(compact_claude.commands.is_empty());
    assert!(compact_claude.partial_commands);

    let commands: Vec<artisan_api::SlashCommand> =
        get_json(&editor, "/engines/claude/commands").await;
    assert_eq!(commands.as_slice(), legacy_claude.commands.as_ref());

    let compact_engines: Vec<artisan_api::EngineStatus> =
        get_json(&editor, "/engines?compact=true").await;
    let engines_claude = compact_engines
        .iter()
        .find(|status| status.engine == EngineId::Claude)
        .expect("Claude is listed in /engines?compact=true");
    assert!(!engines_claude.partial_models);
    assert!(engines_claude.commands.is_empty());
    assert!(engines_claude.partial_commands);
}

fn git(path: &Path, arguments: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(arguments)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_carries_its_repository_address_and_writes_only_when_it_moves() {
    let (dir, address, store) = forge().await;
    let invite = invite(&store).await.unwrap();
    let editor = device(&invite.forge_certificate, address);
    let paired = editor
        .http
        .post(editor.url("/pair"))
        .json(&PairRequest {
            code: invite.code,
            device_name: "repository address".into(),
        })
        .send()
        .await
        .unwrap();
    assert!(paired.status().is_success());
    let folder = dir.path().join("repository");
    std::fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-b", "main"]);
    git(
        &folder,
        &[
            "remote",
            "add",
            "origin",
            "https://user:secret@github.com/artisanstreet/editor.git",
        ],
    );
    let mut changes = store.subscribe_only(|event| matches!(event, Event::Project { .. }));
    let id = ProjectId::new();
    let created = editor
        .http
        .post(editor.url("/projects"))
        .json(&CreateProject {
            id: id.clone(),
            path: folder.display().to_string(),
            name: None,
        })
        .send()
        .await
        .unwrap();
    assert!(created.status().is_success());
    let learned = test_support::wait::within(
        "the project's repository address",
        test_support::wait::LIVENESS,
        async {
            loop {
                if let Event::Project { project } = &changes.recv().await.unwrap().event
                    && let Some(web_url) = &project.web_url
                {
                    return web_url.clone();
                }
            }
        },
    )
    .await;
    assert_eq!(learned, "https://github.com/artisanstreet/editor");
    let head = store.head();
    store.set_project_web_url(&id, Some(learned)).await.unwrap();
    assert_eq!(store.head(), head);
}
