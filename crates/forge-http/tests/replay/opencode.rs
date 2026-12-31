use super::replaying;
use artisan_api::{EngineId, RunStatus};

#[tokio::test(flavor = "multi_thread")]
async fn an_opencode_permission_is_allowed_without_the_user_and_the_turn_finishes() {
    let replay = replaying(EngineId::OpenCode, "permission").await;
    let thread = replay.thread().await;
    let since = replay.head().await;
    replay.send(&thread, "Echo hello").await;
    let screen = replay.settled(since, &thread, 1).await;
    assert_eq!(screen.runs(&thread), [(RunStatus::Done, None)]);
    assert_eq!(
        screen.transcript(&thread),
        [
            "you: Echo hello (Done)",
            "assistant: I'll run the shell command first. (Done)",
            "shell: echo hello (Done)",
            "assistant: It printed hello. (Done)",
        ]
    );
}
