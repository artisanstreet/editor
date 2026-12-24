use super::{scenario, setting_requests};
use crate::{ResidentNews, Turn};
use artisan_api::{EngineConfig, EngineId, Permissions, RunStatus};
use serde_json::json;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use test_support::wait::{LIVENESS, eventually};

fn with_another_server(mut turn: Turn) -> Turn {
    turn.launch.gateway_mcp.push((
        "artisan_browser".to_owned(),
        "http://127.0.0.1:1/mcp".to_owned(),
    ));
    turn
}

fn traces(dir: &Path) -> String {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap_or_default())
        .collect()
}

async fn traced(dir: &Path, note: &str) {
    eventually(note, LIVENESS, || {
        std::future::ready(traces(dir).contains(note))
    })
    .await;
}

async fn done(running: &mut scenario::Running) {
    let outcome = running.outcome(LIVENESS).await.expect("the run ends");
    assert_eq!(
        outcome.run_outcome().status(),
        RunStatus::Done,
        "{outcome:?}"
    );
}

async fn woke(running: &mut scenario::Running) {
    assert!(matches!(running.news().await, ResidentNews::Woke { .. }));
}

#[tokio::test]
async fn a_woken_session_is_taken_over_although_its_servers_changed() {
    let dir = tempfile::tempdir().unwrap();
    let trace_dir = dir.path().join("data/traces");
    let mut turn = scenario::turn(dir.path(), "claude-background-agent", &[]);
    turn.trace_dir = Some(trace_dir.clone());
    let mut parked = scenario::start(turn.clone());
    done(&mut parked).await;
    woke(&mut parked).await;
    let mut woken = scenario::resume_with(with_another_server(turn), Arc::new(super::WallClock));
    done(&mut woken).await;
    traced(&trace_dir, "exited").await;
    assert!(
        traces(&trace_dir).contains("closing stdin: result"),
        "the process that woke answers and closes on its own"
    );
}

#[tokio::test]
async fn a_message_reaches_the_working_session_although_its_servers_changed() {
    let dir = tempfile::tempdir().unwrap();
    let turn = scenario::turn(dir.path(), "claude-monitor-steer", &[]);
    let mut parked = scenario::start_with(turn.clone(), Arc::new(scenario::Elapsed));
    done(&mut parked).await;
    let replied = dir.path().join("replied");
    eventually("the parked session to answer", LIVENESS, || {
        std::future::ready(replied.exists())
    })
    .await;
    let mut next = with_another_server(turn);
    next.input.text = "change course".to_owned();
    let mut adopting = scenario::start_with(next, Arc::new(scenario::Elapsed));
    done(&mut adopting).await;
    assert!(
        std::fs::read_to_string(dir.path().join("steer"))
            .unwrap()
            .contains("change course")
    );
}

#[derive(Clone, Copy, Debug)]
enum Death {
    BeforeTheTakeover,
    AfterTheTakeover,
}

#[tokio::test]
async fn a_session_that_dies_after_it_woke_is_resumed_in_a_new_process() {
    for death in [Death::BeforeTheTakeover, Death::AfterTheTakeover] {
        let dir = tempfile::tempdir().unwrap();
        let gate_path = dir.path().join("end-gate");
        let gate = File::create(&gate_path).unwrap();
        gate.lock().unwrap();
        let trace_dir = dir.path().join("data/traces");
        let mut turn = scenario::turn(
            dir.path(),
            "claude-dies-woken",
            &[("ARTISAN_TEST_END_GATE", &gate_path.to_string_lossy())],
        );
        turn.trace_dir = Some(trace_dir.clone());
        let mut parked = scenario::start(turn.clone());
        done(&mut parked).await;
        woke(&mut parked).await;
        let mut woken = match death {
            Death::BeforeTheTakeover => {
                gate.unlock().unwrap();
                traced(&trace_dir, "exited").await;
                scenario::resume_with(turn, Arc::new(super::WallClock))
            }
            Death::AfterTheTakeover => {
                let woken = scenario::resume_with(turn, Arc::new(super::WallClock));
                traced(&trace_dir, "a new run takes over the parked session").await;
                gate.unlock().unwrap();
                woken
            }
        };
        done(&mut woken).await;
        assert!(
            std::fs::read_to_string(dir.path().join("recovered"))
                .unwrap()
                .contains("Continue from where you left off"),
            "{death:?}"
        );
    }
}

#[tokio::test]
async fn a_dead_session_nobody_picks_up_closes_with_forge() {
    let dir = tempfile::tempdir().unwrap();
    let gate_path = dir.path().join("end-gate");
    File::create(&gate_path).unwrap();
    let turn = scenario::turn(
        dir.path(),
        "claude-dies-woken",
        &[("ARTISAN_TEST_END_GATE", &gate_path.to_string_lossy())],
    );
    let mut parked = scenario::start(turn);
    done(&mut parked).await;
    woke(&mut parked).await;
    parked.close_residents().await;
    assert!(matches!(parked.news().await, ResidentNews::Closed { .. }));
}

#[tokio::test]
async fn a_wake_whose_session_is_gone_ends_without_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let turn = scenario::turn(dir.path(), "claude-background-agent", &[]);
    done(&mut scenario::resume_with(turn, Arc::new(super::WallClock))).await;
}

#[test]
fn a_kept_session_is_told_only_the_settings_that_changed() {
    let applied = EngineConfig::new(EngineId::Claude);
    assert!(setting_requests(&applied, &applied).is_empty());
    let mut wanted = applied.clone();
    wanted.model = Some("claude-opus-5-6".to_owned());
    wanted.effort = Some("high".to_owned());
    wanted.speed = Some("fast".to_owned());
    wanted.permissions = Permissions::Full;
    let sent = |from: &EngineConfig, to: &EngineConfig| -> Vec<serde_json::Value> {
        setting_requests(from, to)
            .into_iter()
            .map(|request| request["request"].clone())
            .collect()
    };
    let mut asking = applied;
    asking.permissions = Permissions::Auto;
    assert_eq!(
        sent(&asking, &wanted),
        [
            json!({ "subtype": "set_permission_mode", "mode": "bypassPermissions" }),
            json!({ "subtype": "set_model", "model": "claude-opus-5-6" }),
            json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": "high", "fastMode": true } }),
        ]
    );
    let mut unset = wanted.clone();
    unset.model = None;
    assert_eq!(sent(&wanted, &unset), [json!({ "subtype": "set_model" })]);
}
