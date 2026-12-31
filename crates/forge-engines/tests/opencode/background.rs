use super::decoder::Decoder;
use crate::{EngineEvent, LiveKind};
use artisan_api::{ItemKind, Status, TextContent};
use serde_json::{Value, json};

fn feed(decoder: &mut Decoder, id: u32, kind: &str, data: &Value) -> Vec<EngineEvent> {
    decoder
        .feed(&json!({ "id": format!("evt_{id}"), "type": kind, "data": data }).to_string())
        .unwrap()
}

fn statuses(decoder: &mut Decoder, id: u32, kind: &str, data: &Value) -> Vec<String> {
    feed(decoder, id, kind, data)
        .into_iter()
        .filter_map(|event| {
            if let EngineEvent::Live {
                target: LiveKind::Status,
                text,
                ..
            } = event
            {
                Some(text)
            } else {
                None
            }
        })
        .collect()
}

pub(super) fn start_shell(
    session: &str,
    call: &str,
    command: &str,
    shell: &str,
    start: u32,
) -> [(u32, &'static str, Value); 3] {
    [
        (
            start,
            "session.tool.input.started",
            json!({"sessionID":session,"id":call,"name":"shell"}),
        ),
        (
            start + 1,
            "session.tool.called",
            json!({"sessionID":session,"id":call,"input":{"command":command,"background":true}}),
        ),
        (
            start + 2,
            "session.tool.success",
            json!({"sessionID":session,"id":call,"metadata":{"status":"running","shellID":shell,"truncated":false},"content":[{"type":"text","text":format!("Command moved to the background (shell ID: {shell})")}]}),
        ),
    ]
}

#[test]
fn the_wait_is_announced_only_between_turns_while_a_shell_runs() {
    let session = "ses_root";
    let call = "call_1";
    let mut decoder = Decoder::new(Some(session.to_owned()));
    let root = json!({ "sessionID": session });
    let mut seen = statuses(&mut decoder, 0, "session.execution.started", &root);
    for (id, kind, data) in start_shell(session, call, "sleep 60", "sh_1", 1) {
        seen.extend(statuses(&mut decoder, id, kind, &data));
    }
    assert!(
        seen.is_empty(),
        "the model is still in its turn, so it is not waiting: {seen:?}"
    );
    assert_eq!(
        statuses(&mut decoder, 4, "session.execution.succeeded", &root),
        ["OpenCode is waiting on a background job"],
        "the turn ended with the shell still running"
    );
    assert_eq!(
        statuses(&mut decoder, 5, "session.execution.started", &root),
        [""],
        "a new turn is work again, whatever runs behind it"
    );
}

fn agent_item(events: &[EngineEvent], call: &str) -> Option<(Status, bool, Option<String>)> {
    events.iter().rev().find_map(|event| {
        if let EngineEvent::Item {
            key,
            status,
            kind: ItemKind::Agent {
                background, result, ..
            },
            ..
        } = event
            && key == call
        {
            Some((
                *status,
                *background,
                result.as_ref().and_then(|text| match text {
                    TextContent::Inline(text) => Some(text.clone()),
                    TextContent::Stored(_) => None,
                }),
            ))
        } else {
            None
        }
    })
}

fn launch_subagent(
    decoder: &mut Decoder,
    base_id: u32,
    session: &str,
    call: &str,
    child: &str,
    background_input: bool,
) -> Vec<EngineEvent> {
    feed(
        decoder,
        base_id,
        "session.tool.input.started",
        &json!({ "sessionID": session, "id": call, "name": "subagent" }),
    );
    feed(
        decoder,
        base_id + 1,
        "session.tool.called",
        &json!({
            "sessionID": session,
            "id": call,
            "input": { "agent": "explore", "description": call, "prompt": "work", "background": background_input }
        }),
    );
    feed(
        decoder,
        base_id + 2,
        "session.created",
        &json!({ "sessionID": child, "parentID": session, "agent": "explore", "title": call }),
    );
    feed(
        decoder,
        base_id + 3,
        "session.tool.progress",
        &json!({ "sessionID": session, "id": call, "metadata": { "sessionID": child, "status": "running" } }),
    );
    feed(
        decoder,
        base_id + 4,
        "session.tool.success",
        &json!({
            "sessionID": session,
            "id": call,
            "metadata": { "sessionID": child, "status": "running" },
            "content": [{ "type": "text", "text": format!("The subagent is working in the background (sessionID: {child}).") }]
        }),
    )
}

fn subagent_notice(
    decoder: &mut Decoder,
    id: u32,
    session: &str,
    inbox: &str,
    child: &str,
    state: &str,
    text: &str,
) -> Vec<EngineEvent> {
    feed(
        decoder,
        id,
        "session.inbox.enqueued",
        &json!({
            "sessionID": session,
            "inboxID": inbox,
            "item": {
                "type": "synthetic",
                "payload": {
                    "text": text,
                    "metadata": { "source": "subagent", "childID": child, "agent": "explore", "state": state }
                }
            }
        }),
    )
}

#[test]
fn background_subagent_stays_running_and_holds_turn_until_followup_finishes() {
    let session = "ses_root";
    let child = "ses_child_1";
    let call = "call_sub_1";
    let mut decoder = Decoder::new(Some(session.to_owned()));
    let root = json!({ "sessionID": session });

    feed(&mut decoder, 0, "session.execution.started", &root);
    let launched = launch_subagent(&mut decoder, 1, session, call, child, true);
    assert_eq!(
        agent_item(&launched, call),
        Some((Status::Running, true, None)),
        "launching a background subagent must keep the agent Running without the launch notice as its result"
    );

    let after_parent_turn = statuses(&mut decoder, 10, "session.execution.succeeded", &root);
    assert!(
        matches!(after_parent_turn.as_slice(), [status] if !status.is_empty()),
        "{after_parent_turn:?}"
    );
    assert!(
        !decoder.idle(),
        "run must stay alive while the background subagent is still running"
    );

    let ignored = subagent_notice(
        &mut decoder,
        11,
        "ses_unrelated",
        "in_unrelated",
        child,
        "completed",
        "wrong session",
    );
    assert_eq!(ignored, <[EngineEvent; 0]>::default());
    assert!(!decoder.idle());

    let report = "<subagent sessionID=\"ses_child_1\" state=\"completed\">\nAll clean\n</subagent>";
    let notified = subagent_notice(
        &mut decoder,
        12,
        session,
        "in_sub_1",
        child,
        "completed",
        report,
    );
    assert_eq!(
        agent_item(&notified, call),
        Some((Status::Done, true, Some(report.to_owned())))
    );
    assert!(
        !decoder.idle(),
        "the enqueued synthetic notification must keep the run alive until delivered and processed"
    );

    feed(
        &mut decoder,
        13,
        "session.inbox.delivered",
        &json!({ "sessionID": session, "inboxID": "in_sub_1" }),
    );
    feed(&mut decoder, 14, "session.execution.started", &root);
    assert!(!decoder.idle());
    feed(&mut decoder, 15, "session.execution.succeeded", &root);
    assert!(decoder.idle());
}

#[test]
fn background_subagent_error_and_cancelled_notifications_and_midrun_backgrounding() {
    let session = "ses_root";
    let mut decoder = Decoder::new(Some(session.to_owned()));
    let root = json!({ "sessionID": session });

    feed(&mut decoder, 0, "session.execution.started", &root);
    let first = launch_subagent(&mut decoder, 1, session, "call_a", "ses_a", false);
    assert_eq!(
        agent_item(&first, "call_a"),
        Some((Status::Running, true, None))
    );
    let second = launch_subagent(&mut decoder, 10, session, "call_b", "ses_b", true);
    assert_eq!(
        agent_item(&second, "call_b"),
        Some((Status::Running, true, None))
    );

    feed(&mut decoder, 20, "session.execution.succeeded", &root);
    assert!(!decoder.idle());

    let failed = subagent_notice(
        &mut decoder,
        21,
        session,
        "in_a",
        "ses_a",
        "error",
        "Subagent failed",
    );
    assert_eq!(
        agent_item(&failed, "call_a"),
        Some((Status::Failed, true, Some("Subagent failed".to_owned())))
    );
    feed(
        &mut decoder,
        22,
        "session.inbox.delivered",
        &json!({ "sessionID": session, "inboxID": "in_a" }),
    );
    assert!(
        !decoder.idle(),
        "second background subagent is still running"
    );

    let cancelled = subagent_notice(
        &mut decoder,
        23,
        session,
        "in_b",
        "ses_b",
        "cancelled",
        "Subagent cancelled",
    );
    assert_eq!(
        agent_item(&cancelled, "call_b"),
        Some((
            Status::Cancelled,
            true,
            Some("Subagent cancelled".to_owned()),
        ))
    );
    feed(
        &mut decoder,
        24,
        "session.inbox.delivered",
        &json!({ "sessionID": session, "inboxID": "in_b" }),
    );
    assert!(decoder.idle());
}
