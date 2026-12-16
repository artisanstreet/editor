use super::replaying;
use artisan_api::{Answer, Decision, EngineId, ItemKind, Permissions, RunStatus, Status};

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_command_approval_answered_by_the_user_reaches_codex_and_the_turn_finishes() {
    let replay = replaying(EngineId::Codex, "approval").await;
    let thread = replay.thread(Permissions::Auto).await;
    let since = replay.head().await;
    replay.send(&thread, "Touch a.txt twice").await;
    let asking = replay
        .events(
            since,
            "ChatGPT to ask before running the command",
            |screen| {
                screen
                    .item(&thread, |item| {
                        item.status == Status::AwaitingUser
                            && matches!(item.kind, ItemKind::Tool { .. })
                    })
                    .is_some()
                    || screen.finished(&thread) > 0
            },
        )
        .await;
    let gated = asking
        .item(&thread, |item| item.status == Status::AwaitingUser)
        .unwrap_or_else(|| {
            panic!(
                "the command waits for the user, but the run ended: {:?}",
                asking.runs(&thread)
            )
        })
        .id
        .clone();
    replay
        .answer(
            &gated,
            &Answer::Approval {
                decision: Decision::AllowAlways,
            },
        )
        .await;
    let screen = replay.settled(since, &thread, 1).await;
    assert_eq!(screen.runs(&thread), [(RunStatus::Done, None)]);
    assert_eq!(
        screen.transcript(&thread),
        [
            "you: Touch a.txt twice (Done)",
            "assistant: I’ll run the two requested shell calls separately, requesting escalation for each. (Done)",
            "shell: touch a.txt (Done)",
            "shell: touch a.txt (Done)",
            "assistant: done (Done)",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_session_held_by_another_process_fails_the_follow_up_and_says_why() {
    let replay = replaying(EngineId::Codex, "resume-held-elsewhere").await;
    let thread = replay.thread(Permissions::Auto).await;
    let since = replay.head().await;
    replay.send(&thread, "Take notes").await;
    replay.settled(since, &thread, 1).await;
    replay.send(&thread, "Add the follow-up").await;
    let screen = replay.settled(since, &thread, 2).await;
    let runs = screen.runs(&thread);
    assert!(
        matches!(
            runs.as_slice(),
            [(RunStatus::Done, None), (RunStatus::Failed, Some(error))]
                if error.contains("open in another ChatGPT process")
        ),
        "the follow-up fails and names the other ChatGPT process: {runs:?}"
    );
    let shown = screen.transcript(&thread);
    let refused = [
        "you: Take notes (Done)",
        "assistant: Noted. (Done)",
        "you: Add the follow-up (Failed)",
    ]
    .map(str::to_owned);
    assert_eq!(
        shown.get(..refused.len()),
        Some(refused.as_slice()),
        "the refused message shows as failed, not running: {shown:?}"
    );
    assert!(
        shown
            .get(refused.len())
            .is_some_and(|error| error.starts_with("error: ")
                && error.contains("open in another ChatGPT process")),
        "the thread says why: {shown:?}"
    );
    assert_eq!(shown.len(), refused.len() + 1, "{shown:?}");
}
