use super::decoder::Decoder;
use crate::EngineEvent;
use artisan_api::{ItemKind, Phase, Status};
use serde_json::{Value, json};

const ROOT: &str = "ses_root";

fn feed(decoder: &mut Decoder, id: u32, kind: &str, data: &Value) -> Vec<EngineEvent> {
    decoder
        .feed(&json!({ "id": format!("evt_{id}"), "type": kind, "data": data }).to_string())
        .unwrap()
}

fn status_of(events: &[EngineEvent], wanted: &str) -> Option<Status> {
    events.iter().rev().find_map(|event| match event {
        EngineEvent::Item { key, status, .. } | EngineEvent::Status { key, status }
            if key == wanted =>
        {
            Some(*status)
        }
        EngineEvent::Item { .. }
        | EngineEvent::Status { .. }
        | EngineEvent::Session { .. }
        | EngineEvent::SessionGone
        | EngineEvent::Model { .. }
        | EngineEvent::Title { .. }
        | EngineEvent::Image { .. }
        | EngineEvent::Live { .. }
        | EngineEvent::Usage(_)
        | EngineEvent::Commands(_)
        | EngineEvent::McpServers(_)
        | EngineEvent::InputAccepted { .. }
        | EngineEvent::Parked { .. } => None,
    })
}

#[test]
fn text_finished_before_its_step_failed_is_kept() {
    let mut decoder = Decoder::new(Some(ROOT.to_owned()));
    let text = json!({ "sessionID": ROOT, "assistantMessageID": "msg_1", "ordinal": 0 });
    feed(
        &mut decoder,
        0,
        "session.step.started",
        &json!({ "sessionID": ROOT }),
    );
    feed(&mut decoder, 1, "session.text.started", &text);
    let mut ended = text.clone();
    ended["text"] = json!("Half of the answer");
    feed(&mut decoder, 2, "session.text.ended", &ended);
    let events = feed(
        &mut decoder,
        3,
        "session.step.failed",
        &json!({ "sessionID": ROOT, "error": { "type": "api", "message": "overloaded" } }),
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            EngineEvent::Item { key, status: Status::Done, kind: ItemKind::AssistantMessage { text, .. }, .. }
                if key == "msg_1/0" && text.inline() == Some("Half of the answer")
        )),
        "{events:?}"
    );
}

#[test]
fn an_unclaimed_child_agent_finishes_with_its_session() {
    let mut decoder = Decoder::new(Some(ROOT.to_owned()));
    let child = json!({ "sessionID": "ses_child" });
    feed(
        &mut decoder,
        0,
        "session.created",
        &json!({ "sessionID": "ses_child", "parentID": ROOT, "title": "Audit", "agent": "general" }),
    );
    let started = feed(&mut decoder, 1, "session.step.started", &child);
    assert_eq!(
        status_of(&started, "agent:ses_child"),
        Some(Status::Running)
    );
    let finished = feed(&mut decoder, 2, "session.execution.succeeded", &child);
    assert_eq!(status_of(&finished, "agent:ses_child"), Some(Status::Done));
}

#[test]
fn a_shell_exit_without_a_code_waits_for_its_result() {
    let mut decoder = Decoder::new(Some(ROOT.to_owned()));
    let call = "call_1";
    feed(
        &mut decoder,
        0,
        "session.tool.input.started",
        &json!({ "sessionID": ROOT, "id": call, "name": "shell" }),
    );
    feed(
        &mut decoder,
        1,
        "session.tool.called",
        &json!({ "sessionID": ROOT, "id": call, "input": { "command": "make", "background": true } }),
    );
    feed(
        &mut decoder,
        2,
        "session.tool.success",
        &json!({ "sessionID": ROOT, "id": call,
            "metadata": { "status": "running", "shellID": "sh_1", "truncated": false },
            "content": [{ "type": "text", "text": "Command moved to the background (shell ID: sh_1)" }] }),
    );
    let exited = feed(
        &mut decoder,
        3,
        "shell.exited",
        &json!({ "id": "sh_1", "status": "exited" }),
    );
    assert_eq!(status_of(&exited, call), None, "{exited:?}");
    let reported = feed(
        &mut decoder,
        4,
        "session.inbox.enqueued",
        &json!({ "sessionID": ROOT, "inboxID": "in_1", "item": { "type": "synthetic", "payload": {
            "text": "make: *** [all] Error 2",
            "metadata": { "source": "shell", "shellID": "sh_1", "state": "completed", "exit": 2 },
        } } }),
    );
    assert_eq!(status_of(&reported, call), Some(Status::Failed));
}

#[test]
fn manual_compaction_keeps_the_run_busy_and_reuses_one_item_key() {
    let mut decoder = Decoder::new(Some(ROOT.to_owned()));
    let started = decoder.start_compaction(ROOT);
    assert_eq!(
        status_of(&started, "compaction:ses_root:1"),
        Some(Status::Running)
    );
    assert!(!decoder.idle());
    let native_started = feed(
        &mut decoder,
        1,
        "session.compaction.started",
        &json!({ "sessionID": ROOT }),
    );
    assert!(
        native_started.is_empty(),
        "session.compaction.started must not emit a duplicate compaction item: {native_started:?}"
    );
    let ended = feed(
        &mut decoder,
        2,
        "session.compaction.ended",
        &json!({ "sessionID": ROOT }),
    );
    assert_eq!(
        status_of(&ended, "compaction:ses_root:1"),
        Some(Status::Done)
    );
    assert!(decoder.idle());
}

fn step(decoder: &mut Decoder, id: u32, text: &str, finish: &str) -> Vec<EngineEvent> {
    let message =
        json!({ "sessionID": ROOT, "assistantMessageID": format!("msg_{id}"), "ordinal": 0 });
    let mut ended = message.clone();
    ended["text"] = json!(text);
    let mut events = feed(
        decoder,
        id * 10,
        "session.step.started",
        &json!({ "sessionID": ROOT }),
    );
    events.extend(feed(decoder, id * 10 + 1, "session.text.started", &message));
    events.extend(feed(decoder, id * 10 + 2, "session.text.ended", &ended));
    if finish == "tool-calls" {
        let call = format!("call_{id}");
        feed(
            decoder,
            id * 10 + 3,
            "session.tool.input.started",
            &json!({ "sessionID": ROOT, "id": call, "name": "shell" }),
        );
        events.extend(feed(
            decoder,
            id * 10 + 5,
            "session.tool.called",
            &json!({ "sessionID": ROOT, "id": call, "input": { "command": "git push" } }),
        ));
    }
    events.extend(feed(
        decoder,
        id * 10 + 4,
        "session.step.ended",
        &json!({ "sessionID": ROOT, "finish": finish }),
    ));
    events
}

fn replies_shown(events: &[EngineEvent]) -> Vec<String> {
    let mut said: Vec<(String, String, Phase)> = Vec::new();
    for event in events {
        if let EngineEvent::Item {
            key,
            kind: ItemKind::AssistantMessage { text, phase },
            ..
        } = event
        {
            let entry = (
                key.clone(),
                text.inline().unwrap_or_default().to_owned(),
                *phase,
            );
            match said.iter_mut().find(|(known, ..)| known == key) {
                Some(known) => *known = entry,
                None => said.push(entry),
            }
        }
    }
    said.into_iter()
        .filter(|(_, _, phase)| *phase == Phase::Final)
        .map(|(_, text, _)| text)
        .collect()
}

#[test]
fn the_marked_reply_stays_when_work_and_a_closing_remark_follow_it() {
    let mut decoder = Decoder::new(Some(ROOT.to_owned()));
    let mut events = step(
        &mut decoder,
        1,
        "[[artisan:final]]\nThe fix is in PR 15.",
        "tool-calls",
    );
    events.extend(step(&mut decoder, 2, "Done, pushed.", "stop"));
    assert_eq!(replies_shown(&events), ["The fix is in PR 15."]);
}

#[test]
fn a_reply_the_user_answered_stays() {
    let mut decoder = Decoder::new(Some(ROOT.to_owned()));
    let mut events = step(
        &mut decoder,
        1,
        "[[artisan:final]]\nWhich colour do you want?",
        "stop",
    );
    decoder.prompt_sent("msg_user", None);
    events.extend(feed(
        &mut decoder,
        20,
        "session.inbox.delivered",
        &json!({ "sessionID": ROOT, "inboxID": "msg_user" }),
    ));
    events.extend(step(
        &mut decoder,
        3,
        "[[artisan:final]]\nPainted it blue.",
        "stop",
    ));
    assert_eq!(
        replies_shown(&events),
        ["Which colour do you want?", "Painted it blue."]
    );
}
