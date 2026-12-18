use artisan_api::{
    EngineConfig, EngineId, Event, ItemId, ProjectId, Run, RunId, RunOutcome, RunState, ThreadId,
};
use axum::{Json, Router, http::StatusCode, routing::post};
use editor_core::{
    Ae, Clock, Core, EditorFiles, HostConfig, HostId, HostKind, LocalSend, NewThread, RelayRoute,
    Reporting, Services, Wsl, runtime::runtime,
};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use test_support::editor::{
    account::ScriptedAe,
    forge::{StubForge, empty_state},
    wsl::RecordedWsl,
};
use test_support::http::StubServer;
use test_support::wait::{LIVENESS, wait_until};

#[derive(Default)]
struct Seen {
    refusals: usize,
    batches: Vec<Value>,
}

struct Sink {
    server: StubServer,
    seen: Arc<Mutex<Seen>>,
}

impl Sink {
    fn refusing(refusals: usize) -> Self {
        let seen = Arc::new(Mutex::new(Seen {
            refusals,
            batches: Vec::new(),
        }));
        let shared = Arc::clone(&seen);
        let router = Router::new().route(
            "/v1/telemetry",
            post(move |Json(batch): Json<Value>| async move {
                let mut seen = shared.lock().expect("lock what Core received");
                seen.batches.push(batch);
                if seen.refusals > 0 {
                    seen.refusals -= 1;
                    (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})))
                } else {
                    (StatusCode::ACCEPTED, Json(json!({"accepted": 1})))
                }
            }),
        );
        Self {
            server: runtime().block_on(StubServer::serve(router)),
            seen,
        }
    }

    fn open(&self, directory: &Path) -> Core {
        let services = Services::new(
            self.server.url(),
            Ae::new(ScriptedAe::new(|_| Ok(String::new()))),
            RelayRoute::Off,
            Clock::system(),
            Wsl::new(RecordedWsl),
        )
        .with_reporting(Reporting::Every(Duration::from_millis(1)));
        Core::with_services(
            EditorFiles {
                dir: directory.to_owned(),
            },
            services,
        )
        .expect("open editor")
    }

    fn batches(&self) -> Vec<Value> {
        self.seen
            .lock()
            .expect("lock what Core received")
            .batches
            .clone()
    }

    fn events(&self) -> Vec<Value> {
        self.batches()
            .iter()
            .flat_map(|batch| {
                batch["events"]
                    .as_array()
                    .expect("a batch lists its events")
                    .clone()
            })
            .collect()
    }

    fn wait_for(&self, core: &mut Core, kind: &str) -> Value {
        let mut found = None;
        wait_until(kind, LIVENESS, || {
            core.drain();
            found = self
                .events()
                .into_iter()
                .find(|event| event["event"]["kind"] == kind);
            found.is_some()
        });
        found.expect("invariant: the wait ended on this event")["event"].clone()
    }
}

fn share(core: &mut Core, key: &str, on: bool) {
    core.set_setting(key, on.into()).expect("switch a setting");
    core.drain();
}

fn queue_file(directory: &Path) -> Value {
    match std::fs::read(directory.join("telemetry.json")) {
        Ok(text) => serde_json::from_slice(&text).expect("decode the queue"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(error) => panic!("read the queue: {error}"),
    }
}

#[test]
fn nothing_is_identified_or_sent_until_agreed_and_withdrawing_replaces_the_id() {
    let sink = Sink::refusing(0);
    let directory = tempfile::tempdir().unwrap();
    let mut core = sink.open(directory.path());
    share(&mut core, "notifications", false);
    assert!(core.telemetry().install_id().is_none());

    share(&mut core, "share_usage", true);
    let first = core.telemetry().install_id().unwrap().clone();
    share(&mut core, "notifications", true);
    let switched = sink.wait_for(&mut core, "setting_switched");
    assert_eq!(
        switched,
        json!({"kind": "setting_switched", "setting": "notifications", "on": true}),
        "only the change made after agreeing is sent"
    );
    assert_eq!(sink.batches()[0]["install_id"], first.as_str());

    share(&mut core, "share_usage", false);
    assert!(core.telemetry().install_id().is_none());
    wait_until("forget the id on disk", LIVENESS, || {
        queue_file(directory.path())["install"].is_null()
    });
    share(&mut core, "share_usage", true);
    assert_ne!(core.telemetry().install_id(), Some(&first));
}

#[test]
fn events_core_could_not_take_are_kept_and_sent_again_under_the_same_ids() {
    let sink = Sink::refusing(2);
    let directory = tempfile::tempdir().unwrap();
    let mut core = sink.open(directory.path());
    share(&mut core, "share_usage", true);
    share(&mut core, "notifications", false);
    wait_until("deliver after two refusals", LIVENESS, || {
        sink.batches().len() >= 3 && queue_file(directory.path())["install"]["queue"] == json!([])
    });
    let ids: Vec<_> = sink
        .events()
        .iter()
        .map(|event| event["id"].clone())
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
}

#[test]
fn crash_reports_are_agreed_to_separately_from_usage() {
    let sink = Sink::refusing(0);
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("settings.json"),
        json!({"share_crashes": true}).to_string(),
    )
    .unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let state = files.paths().unwrap().state().to_owned();
    let version = env!("CARGO_PKG_VERSION");
    let write = |folder: &str, value: Value| {
        let folder = state.join(folder).join(artisan_paths::App::Editor.id());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(format!("{}.json", value["pid"])),
            value.to_string(),
        )
        .unwrap();
    };
    write(
        "runs",
        json!({"version": version, "pid": 1, "started_ms": 5}),
    );
    write(
        "runs",
        json!({"version": version, "pid": 2, "started_ms": 5}),
    );
    write(
        "runs",
        json!({"version": "0.0.1", "pid": 3, "started_ms": 5}),
    );
    write(
        "crash-records",
        json!({
            "version": "0.0.2 (abcdef1)", "pid": 1, "at_ms": 9,
            "location": "crates/a.rs:1:2",
            "frames": [{"module": "editor", "offset": 255}]
        }),
    );

    let mut core = sink.open(directory.path());
    share(&mut core, "notifications", false);
    let crash = sink.wait_for(&mut core, "crashed");
    assert_eq!(
        crash,
        json!({
            "kind": "crashed", "location": "crates/a.rs:1:2",
            "version": "0.0.2", "commit": "abcdef1",
            "frames": [{"module": "editor", "offset": "0xff"}]
        })
    );
    sink.wait_for(&mut core, "unclean_exit");
    wait_until("deliver everything", LIVENESS, || {
        queue_file(directory.path())["install"]["queue"] == json!([])
    });
    let mut kinds: Vec<_> = sink
        .events()
        .iter()
        .map(|event| event["event"]["kind"].as_str().unwrap().to_owned())
        .collect();
    kinds.sort();
    kinds.dedup();
    assert_eq!(
        kinds,
        ["crashed", "unclean_exit"],
        "no usage, and neither the panicked run nor the one an update ended counts as unclean"
    );
}

fn run(thread: &str, id: &str, model: &str, state: RunState) -> Event {
    let mut config = EngineConfig::new(EngineId::Claude);
    config.effort = Some("high".into());
    Event::Run {
        run: Run {
            config: Some(config),
            id: RunId(id.into()),
            thread_id: ThreadId(thread.into()),
            engine: EngineId::Claude,
            model: Some(model.into()),
            input_cutoff: 0,
            usage: artisan_api::Usage {
                input: 10,
                output: 4,
                ..artisan_api::Usage::default()
            },
            state,
            session_id: None,
            seq: 1,
            started_at: 1_000,
            continuation: None,
            seat: artisan_api::Seat::default(),
        },
    }
}

#[test]
fn only_runs_started_from_this_editor_are_reported_without_private_names() {
    let sink = Sink::refusing(0);
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let forge = runtime().block_on(StubForge::serve(empty_state(), Router::new()));
    files
        .update_hosts(|known| {
            known.hosts.push(HostConfig {
                id: HostId::local(),
                name: "Studio".to_owned(),
                address: forge.address().to_owned(),
                fingerprint: forge.fingerprint().to_owned(),
                kind: HostKind::Local,
            });
        })
        .unwrap();
    let mut core = sink.open(directory.path());
    core.account_mut().use_local();
    share(&mut core, "share_usage", true);
    wait_until("connect to the Forge", LIVENESS, || {
        core.drain();
        core.host(&HostId::local())
            .is_some_and(editor_core::HostData::is_live)
    });

    let failed = || RunState::Finished {
        outcome: RunOutcome::Failed,
        error: Some("secret failure in /home/ada".into()),
        ended_at: 4_500,
    };
    let host = core.host_mut(&HostId::local()).unwrap();
    let attempt = host.send_receipt().attempt();
    host.begin_send(LocalSend {
        attempt,
        thread: ThreadId("mine".into()),
        message: ItemId("message".into()),
        text: "secret prompt".into(),
        images: Vec::new(),
        create: Some(NewThread {
            project: ProjectId("secret-project".into()),
            config: EngineConfig::new(EngineId::Claude),
        }),
    });
    forge.publish(run("theirs", "other-run", "claude-opus-5-5", failed()));
    forge.publish(run(
        "mine",
        "my-run",
        "acme-internal-model",
        RunState::Running,
    ));
    forge.publish(run("mine", "my-run", "acme-internal-model", failed()));

    assert_eq!(
        sink.wait_for(&mut core, "run_finished"),
        json!({
            "kind": "run_finished", "engine": "claude", "model": "other",
            "outcome": "failed", "seconds": 3, "input_tokens": 10, "output_tokens": 4
        })
    );
    assert_eq!(
        sink.wait_for(&mut core, "run_started"),
        json!({
            "kind": "run_started", "engine": "claude", "model": "other",
            "effort": "high", "new_thread": true
        })
    );
    let sent = Value::from(sink.batches()).to_string();
    for private in ["secret", "acme", "mine", "theirs", "opus"] {
        assert!(!sent.contains(private), "{private} was sent: {sent}");
    }
}
