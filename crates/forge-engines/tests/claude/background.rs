use super::scenario;
use artisan_api::RunStatus;
use std::time::Duration;

#[tokio::test]
async fn a_turn_ends_when_claude_replays_queued_messages_as_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut running = scenario::start(scenario::turn(dir.path(), "claude-coalesced-steer", &[]));
    let ready = dir.path().join("ready");
    test_support::wait::eventually(
        "Claude to read the first message",
        test_support::wait::LIVENESS,
        || std::future::ready(ready.exists()),
    )
    .await;
    running.steer("and this").await;
    let outcome = running.outcome(Duration::from_secs(10)).await.expect(
        "one replay covering both queued messages answers them both, so the reply ends the run",
    );
    assert_eq!(
        outcome.run_outcome().status(),
        RunStatus::Done,
        "{:?}",
        outcome.error()
    );
    assert!(
        dir.path().join("input_closed").exists(),
        "input closes after the reply"
    );
}

#[tokio::test]
async fn a_message_after_a_parked_reply_reaches_the_session_whose_monitor_still_runs() {
    let dir = tempfile::tempdir().unwrap();
    let turn = scenario::turn(dir.path(), "claude-monitor-steer", &[]);
    let mut parked = scenario::start_with(turn.clone(), std::sync::Arc::new(scenario::Elapsed));
    let outcome = parked
        .outcome(Duration::from_secs(10))
        .await
        .expect("the reply ends the run although the monitor runs on");
    assert_eq!(
        outcome.run_outcome().status(),
        RunStatus::Done,
        "{:?}",
        outcome.error()
    );
    let replied = dir.path().join("replied");
    test_support::wait::eventually(
        "the parked session to answer Claude's sync",
        test_support::wait::LIVENESS,
        || std::future::ready(replied.exists()),
    )
    .await;
    let mut next = turn;
    next.input = crate::UserInput {
        text: "change course".to_owned(),
        ..crate::UserInput::default()
    };
    let mut adopting = scenario::start_with(next, std::sync::Arc::new(scenario::Elapsed));
    let outcome = adopting
        .outcome(Duration::from_secs(10))
        .await
        .expect("the next message's run ends at its reply");
    assert_eq!(
        outcome.run_outcome().status(),
        RunStatus::Done,
        "{:?}",
        outcome.error()
    );
    assert!(
        std::fs::read_to_string(dir.path().join("steer"))
            .unwrap()
            .contains("change course"),
        "the message reaches the session that still runs the monitor"
    );
    assert!(
        !dir.path().join("input_closed_under_the_monitor").exists(),
        "input must stay open while the monitor runs"
    );
    assert!(
        matches!(adopting.news().await, crate::ResidentNews::Closed { .. }),
        "the session closes once the monitor is gone"
    );
}

#[tokio::test]
async fn a_parked_session_that_closes_its_output_but_lives_on_still_closes() {
    let dir = tempfile::tempdir().unwrap();
    let turn = scenario::turn(dir.path(), "claude-parked-closes-output", &[]);
    let mut parked = scenario::start_with(turn, std::sync::Arc::new(scenario::Elapsed));
    let outcome = parked
        .outcome(Duration::from_secs(10))
        .await
        .expect("the reply ends the run although the monitor runs on");
    assert_eq!(
        outcome.run_outcome().status(),
        RunStatus::Done,
        "{:?}",
        outcome.error()
    );
    assert!(
        matches!(parked.news().await, crate::ResidentNews::Closed { .. }),
        "a session whose output closed is ended, so the work it carried settles"
    );
}

#[tokio::test]
async fn stopping_forge_ends_a_parked_session_whose_monitor_still_runs() {
    let dir = tempfile::tempdir().unwrap();
    let turn = scenario::turn(dir.path(), "claude-monitor-steer", &[]);
    let mut parked = scenario::start_with(turn, std::sync::Arc::new(scenario::Elapsed));
    let outcome = parked
        .outcome(Duration::from_secs(10))
        .await
        .expect("the reply ends the run although the monitor runs on");
    assert_eq!(
        outcome.run_outcome().status(),
        RunStatus::Done,
        "{:?}",
        outcome.error()
    );
    let replied = dir.path().join("replied");
    test_support::wait::eventually(
        "the parked session to answer Claude's sync",
        test_support::wait::LIVENESS,
        || std::future::ready(replied.exists()),
    )
    .await;
    parked.close_residents().await;
    assert!(
        matches!(parked.news().await, crate::ResidentNews::Closed { .. }),
        "the parked session ends with Forge instead of outliving it"
    );
}
