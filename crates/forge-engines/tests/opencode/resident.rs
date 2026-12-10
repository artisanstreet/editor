use super::decoder::Decoder;
use super::resident::{Heard, Stay, settled_statuses};
use crate::{EngineEvent, LiveKind};
use artisan_api::Status;
use serde_json::{Value, json};

const JOBS: Heard = Heard {
    turn_active: false,
    background: true,
};
const QUIET: Heard = Heard {
    turn_active: false,
    background: false,
};

fn feed(decoder: &mut Decoder, id: u32, kind: &str, data: &Value) -> Vec<EngineEvent> {
    decoder
        .feed(&json!({ "id": format!("evt_{id}"), "type": kind, "data": data }).to_string())
        .unwrap()
}

#[test]
fn a_parked_session_wakes_once_opencode_starts_a_turn() {
    assert_eq!(
        Stay::Working.after(JOBS),
        Stay::Working,
        "live background shells keep the session parked"
    );
    assert_eq!(
        Stay::Working.after(QUIET),
        Stay::Settling,
        "the last shell exiting starts the settle grace"
    );
    assert_eq!(
        Stay::Settling.after(JOBS),
        Stay::Working,
        "new background work cancels the settle countdown"
    );
    assert_eq!(
        Stay::Settling.after(Heard {
            turn_active: true,
            ..QUIET
        }),
        Stay::Woken,
        "a follow-up turn started by the shell notification needs a run"
    );
    assert_eq!(
        Stay::Woken.after(QUIET),
        Stay::Woken,
        "a woken session stays woken until claimed"
    );
}

#[test]
fn a_closing_session_reports_the_last_terminal_status_of_each_item() {
    let settled = settled_statuses([
        EngineEvent::Status {
            key: "shell_1".to_owned(),
            status: Status::Running,
        },
        EngineEvent::Status {
            key: "shell_2".to_owned(),
            status: Status::Done,
        },
        EngineEvent::Status {
            key: "shell_1".to_owned(),
            status: Status::Failed,
        },
        EngineEvent::Status {
            key: "server".to_owned(),
            status: Status::Running,
        },
    ]);
    assert_eq!(
        settled,
        vec![
            ("shell_1".to_owned(), Status::Failed),
            ("shell_2".to_owned(), Status::Done),
        ],
        "only terminal statuses are reported"
    );
}

#[test]
fn a_finished_turn_with_a_background_shell_parks_unless_a_subagent_or_inbox_is_active() {
    let session = "ses_root";
    let root = json!({ "sessionID": session });
    let mut decoder = Decoder::new(Some(session.to_owned()));

    feed(&mut decoder, 0, "session.execution.started", &root);
    feed(
        &mut decoder,
        1,
        "session.tool.input.started",
        &json!({ "sessionID": session, "id": "call_srv", "name": "shell" }),
    );
    feed(
        &mut decoder,
        2,
        "session.tool.called",
        &json!({ "sessionID": session, "id": "call_srv", "input": { "command": "editor-web 8790", "background": true } }),
    );
    feed(
        &mut decoder,
        3,
        "session.tool.success",
        &json!({
            "sessionID": session,
            "id": "call_srv",
            "metadata": { "status": "running", "shellID": "sh_srv", "truncated": false },
            "content": [{ "type": "text", "text": "Command moved to the background (shell ID: sh_srv)" }]
        }),
    );
    assert!(
        !decoder.should_park(),
        "an open turn must not park before finishing"
    );

    feed(&mut decoder, 4, "session.execution.succeeded", &root);
    assert!(
        !decoder.idle(),
        "background shell keeps decoder non-idle so side queries and wait-tests still see it"
    );
    assert!(
        decoder.should_park(),
        "a finished turn with only a background shell should park the OpenCode server"
    );
    assert_eq!(decoder.live_keys(), vec!["call_srv".to_owned()]);
    assert_eq!(
        decoder.clear_background_wait(),
        Some(EngineEvent::Live {
            target: LiveKind::Status,
            text: String::new(),
            append: false,
        })
    );
    assert_eq!(decoder.clear_background_wait(), None);

    feed(
        &mut decoder,
        5,
        "session.inbox.enqueued",
        &json!({
            "sessionID": session,
            "inboxID": "in_1",
            "item": {
                "type": "synthetic",
                "payload": {
                    "text": "exited",
                    "metadata": { "source": "shell", "shellID": "sh_srv", "state": "completed", "exit": 0 }
                }
            }
        }),
    );
    assert!(
        !decoder.should_park(),
        "an undelivered inbox notification must not park"
    );
    assert!(!decoder.idle());

    feed(
        &mut decoder,
        6,
        "session.inbox.delivered",
        &json!({ "sessionID": session, "inboxID": "in_1" }),
    );
    assert!(decoder.idle());
    assert!(!decoder.should_park());
}
