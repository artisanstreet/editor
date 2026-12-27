use super::*;

fn feed(decoder: &mut ClaudeDecoder, frame: &Value) -> Result<Vec<EngineEvent>, DecodeError> {
    decoder.feed(&frame.to_string())
}

fn refused_turn(decoder: &mut ClaudeDecoder) {
    feed(
        decoder,
        &json!({ "type": "stream_event", "event": { "type": "message_start", "message": { "id": "m1" } } }),
    )
    .unwrap();
    feed(
        decoder,
        &json!({ "type": "stream_event", "event": { "type": "message_delta", "delta": { "stop_reason": "refusal" }, "usage": {} } }),
    )
    .unwrap();
}

fn result(decoder: &mut ClaudeDecoder) -> Outcome {
    feed(
        decoder,
        &json!({ "type": "result", "subtype": "success", "result": "ok", "usage": {} }),
    )
    .unwrap();
    decoder.take_outcome().expect("a result ends the turn")
}

#[test]
fn a_refusal_ends_only_its_own_turn() {
    let mut decoder = ClaudeDecoder::default();
    refused_turn(&mut decoder);
    assert_eq!(result(&mut decoder), Outcome::Refused);
    feed(
        &mut decoder,
        &json!({ "type": "user", "isReplay": true, "message": { "content": "next" } }),
    )
    .unwrap();
    assert_eq!(result(&mut decoder), Outcome::Done);
}

fn finish(decoder: &mut ClaudeDecoder, frames: &[Value]) -> (Vec<(String, ItemKind)>, Outcome) {
    let mut events: Vec<EngineEvent> = frames
        .iter()
        .flat_map(|frame| feed(decoder, frame).unwrap())
        .collect();
    events.extend(
        feed(
            decoder,
            &json!({ "type": "result", "subtype": "success", "result": "ok", "usage": {} }),
        )
        .unwrap(),
    );
    let outcome = decoder.take_outcome().expect("a result ends the turn");
    let mut shown: Vec<(String, ItemKind)> = Vec::new();
    for event in events {
        if let EngineEvent::Item { key, kind, .. } = event
            && matches!(kind, ItemKind::Error { .. } | ItemKind::Notice { .. })
        {
            match shown.iter_mut().find(|(known, _)| *known == key) {
                Some(slot) => slot.1 = kind,
                None => shown.push((key, kind)),
            }
        }
    }
    (shown, outcome)
}

fn message(id: &str, model: &str, stop: &str) -> [Value; 2] {
    [
        json!({ "type": "stream_event", "event": { "type": "message_start", "message": { "id": id, "model": model } } }),
        json!({ "type": "stream_event", "event": { "type": "message_delta", "delta": { "stop_reason": stop, "stop_details": { "type": stop, "category": "cyber", "explanation": "Cyber safeguards flagged this message." } }, "usage": {} } }),
    ]
}

fn fallback() -> Value {
    json!({
        "type": "system", "subtype": "model_refusal_fallback",
        "original_model": "claude-opus-5-5", "fallback_model": "claude-opus-4-8",
        "api_refusal_category": "cyber",
        "api_refusal_explanation": "Cyber safeguards flagged this message.",
    })
}

#[test]
fn a_refusal_answered_by_the_fallback_model_is_one_reroute_notice_and_a_finished_turn() {
    let mut decoder = ClaudeDecoder::default();
    let [first_start, first_refusal] = message("m1", "claude-opus-5-5", "refusal");
    let [retry_start, retry_refusal] = message("m2", "claude-opus-5-5", "refusal");
    let [answer_start, answer_end] = message("m3", "claude-opus-4-8", "end_turn");
    let (shown, outcome) = finish(
        &mut decoder,
        &[
            first_start,
            first_refusal,
            json!({ "type": "system", "subtype": "informational", "content": "continuing once" }),
            retry_start,
            fallback(),
            retry_refusal,
            answer_start,
            answer_end,
        ],
    );
    let [
        (
            _,
            ItemKind::Notice {
                kind: NoticeKind::Reroute { model, reason, .. },
                text,
            },
        ),
    ] = shown.as_slice()
    else {
        panic!("expected one reroute notice, got {shown:?}");
    };
    assert_eq!(model, "claude-opus-4-8");
    assert_eq!(reason.as_deref(), Some("cyber"));
    assert_eq!(
        text.inline(),
        Some(
            "Stopped before claude-opus-4-8 could answer instead of claude-opus-5-5. Cyber safeguards flagged this message."
        )
    );
    assert_eq!(outcome, Outcome::Done);
}

#[test]
fn a_refusal_by_the_fallback_model_still_refuses_the_turn() {
    let mut decoder = ClaudeDecoder::default();
    let [first_start, first_refusal] = message("m1", "claude-opus-5-5", "refusal");
    let [answer_start, answer_refusal] = message("m2", "claude-opus-4-8", "refusal");
    let (shown, outcome) = finish(
        &mut decoder,
        &[
            first_start,
            fallback(),
            first_refusal,
            answer_start,
            answer_refusal,
        ],
    );
    let [
        (
            _,
            ItemKind::Notice {
                kind: NoticeKind::Reroute { .. },
                ..
            },
        ),
        (
            _,
            ItemKind::Error {
                kind: ErrorKind::Refusal,
                message,
                ..
            },
        ),
    ] = shown.as_slice()
    else {
        panic!("expected a reroute then one refusal, got {shown:?}");
    };
    assert_eq!(
        message.inline(),
        Some(
            "The model’s safeguards flagged this request because it could help someone carry out a cyberattack.\n\nCyber safeguards flagged this message."
        )
    );
    assert_eq!(outcome, Outcome::Refused);
}

#[test]
fn a_refusal_recovered_by_a_later_message_leaves_no_line_and_finishes_the_turn() {
    let mut decoder = ClaudeDecoder::default();
    let [first_start, first_refusal] = message("m1", "claude-opus-5-5", "refusal");
    let [retry_start, retry_end] = message("m2", "claude-opus-5-5", "end_turn");
    let (shown, outcome) = finish(
        &mut decoder,
        &[first_start, first_refusal, retry_start, retry_end],
    );
    assert!(shown.is_empty(), "{shown:?}");
    assert_eq!(outcome, Outcome::Done);
}

#[test]
fn a_malformed_background_snapshot_keeps_the_background_work() {
    let mut decoder = ClaudeDecoder::default();
    feed(
        &mut decoder,
        &json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [{ "task_id": "a1", "parent_task_id": "agent-1" }] }),
    )
    .unwrap();
    assert!(decoder.background_running());
    for malformed in [
        json!({ "type": "system", "subtype": "background_tasks_changed" }),
        json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": "none" }),
        json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [{ "ambient": "yes" }] }),
    ] {
        assert!(matches!(
            feed(&mut decoder, &malformed),
            Err(DecodeError::Background(_))
        ));
        assert!(decoder.background_running(), "{malformed}");
    }
    feed(
        &mut decoder,
        &json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [] }),
    )
    .unwrap();
    assert!(!decoder.background_running());
}

fn permission_request(id: &str, tool: &str, input: &Value) -> Value {
    json!({ "type": "control_request", "request_id": id, "request": {
        "subtype": "can_use_tool", "tool_name": tool, "tool_use_id": format!("toolu-{id}"), "input": input,
    } })
}

#[test]
fn a_malformed_permission_request_is_refused_and_shown() {
    let mut decoder = ClaudeDecoder::default();
    let events = feed(
        &mut decoder,
        &permission_request("r1", "Bash", &json!({ "description": "no command" })),
    )
    .unwrap();
    assert!(
        events.iter().any(|event| matches!(
            event,
            EngineEvent::Item {
                kind: ItemKind::Error { .. },
                ..
            }
        )),
        "{events:?}"
    );
    let replies = decoder.take_replies();
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert_eq!(replies[0]["response"]["request_id"], "r1");
    assert_eq!(replies[0]["response"]["subtype"], "error");
}

#[test]
fn starting_an_agent_waits_on_an_approval_the_user_can_answer() {
    let mut decoder = ClaudeDecoder::default();
    let events = feed(
        &mut decoder,
        &permission_request(
            "r2",
            "Agent",
            &json!({ "description": "Audit the parser", "prompt": "Audit it", "subagent_type": "general-purpose" }),
        ),
    )
    .unwrap();
    let Some(EngineEvent::Item {
        key,
        status: Status::AwaitingUser,
        kind: ItemKind::Tool {
            approval: Some(_), ..
        },
        ..
    }) = events.last()
    else {
        panic!("an approval the user can answer: {events:?}");
    };
    let key = key.clone();
    let answered = decoder.answer(
        &key,
        &Answer::Approval {
            decision: Decision::AllowOnce,
        },
    );
    assert!(
        answered.iter().any(|event| matches!(
            event,
            EngineEvent::Item { key: answered, status: Status::Done, .. } if *answered == key
        )),
        "{answered:?}"
    );
    let replies = decoder.take_replies();
    assert_eq!(replies[0]["response"]["request_id"], "r2");
    assert_eq!(replies[0]["response"]["response"]["behavior"], "allow");
}

#[test]
fn peer_messages_without_ids_keep_separate_rows() {
    let mut decoder = ClaudeDecoder::default();
    let mut keys = Vec::new();
    for body in ["first note", "second note"] {
        let events = feed(
            &mut decoder,
            &json!({ "type": "user", "isReplay": true, "message": { "content": body }, "origin": { "kind": "peer", "name": "reviewer", "body": body } }),
        )
        .unwrap();
        keys.extend(events.into_iter().filter_map(|event| {
            if let EngineEvent::Item {
                key,
                kind: ItemKind::Tool { .. },
                ..
            } = event
            {
                Some(key)
            } else {
                None
            }
        }));
    }
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_ne!(keys[0], keys[1]);
}

fn shell_call(n: usize) -> Value {
    json!({ "type": "assistant", "message": { "id": format!("m{n}"), "content": [
        { "type": "tool_use", "id": format!("t{n}"), "name": "Bash", "input": { "command": "ls" } }
    ] } })
}

#[test]
fn a_long_run_keeps_only_a_bounded_record_of_settled_tools() {
    let mut decoder = ClaudeDecoder::default();
    for n in 0..10_000 {
        feed(&mut decoder, &shell_call(n)).unwrap();
        feed(
            &mut decoder,
            &json!({ "type": "user", "message": { "content": [
                { "type": "tool_result", "tool_use_id": format!("t{n}"), "content": "ok" }
            ] } }),
        )
        .unwrap();
    }
    assert!(
        decoder.tools.len() < 16,
        "{} tools kept",
        decoder.tools.len()
    );
    let replayed = feed(&mut decoder, &shell_call(9_999)).unwrap();
    assert!(
        !replayed
            .iter()
            .any(|event| matches!(event, EngineEvent::Item { key, .. } if key == "t9999")),
        "a replayed call to a settled tool must not reopen it: {replayed:?}"
    );
}

fn reply_costing(decoder: &mut ClaudeDecoder, id: &str, output: u64, session_cost: f64) -> Usage {
    feed(
        decoder,
        &json!({ "type": "assistant", "message": { "id": id, "stop_reason": "end_turn", "content": [{ "type": "text", "text": "Done." }] } }),
    )
    .unwrap();
    let events = feed(
        decoder,
        &json!({ "type": "result", "subtype": "success", "total_cost_usd": session_cost, "usage": { "input_tokens": 3, "output_tokens": output } }),
    )
    .unwrap();
    decoder.take_outcome().expect("a result ends the turn");
    events
        .into_iter()
        .find_map(|event| {
            if let EngineEvent::Usage(usage) = event {
                Some(usage)
            } else {
                None
            }
        })
        .expect("a result reports usage")
}

#[tokio::test]
async fn a_restarted_cli_only_charges_new_work_against_daemons_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("resumed.jsonl");
    let history = [
        "x".repeat(90_000),
        r#"{"type":"cost-state","sessionId":"resumed","totalCostUSD":1.25}"#.into(),
        r#"{"type":"cost-state","sessionId":"resumed","totalCostUSD":1.5}"#.into(),
        r#"{"type":"cost-state","sessionId":"other","totalCostUSD":7.0}"#.into(),
    ];
    std::fs::write(&path, history.join("\n")).unwrap();
    let mut decoder = ClaudeDecoder::resume(&path, "resumed").await;
    let usage = reply_costing(&mut decoder, "m1", 12, 1.75);
    assert_eq!(usage.cost_usd, Some(0.25));
    let mut reset = ClaudeDecoder::resume(&path, "resumed").await;
    assert_eq!(reply_costing(&mut reset, "m2", 4, 0.5).cost_usd, Some(0.5));
}

#[test]
fn a_woken_run_reports_only_what_it_cost() {
    let mut decoder = ClaudeDecoder::default();
    let first = reply_costing(&mut decoder, "m1", 100, 1.5);
    assert_eq!((first.output, first.cost_usd), (100, Some(1.5)));
    decoder.start_next_run();
    let woken = reply_costing(&mut decoder, "m2", 20, 1.75);
    assert_eq!(
        (woken.input, woken.output, woken.cost_usd),
        (3, 20, Some(0.25)),
        "the woken run reported the whole session's usage"
    );
}

#[test]
fn a_turn_without_a_sign_in_fails_as_signed_out_and_hides_claudes_terminal_advice() {
    let advice = json!({
        "type": "assistant",
        "error": "authentication_failed",
        "message": { "id": "m1", "role": "assistant", "model": "<synthetic>", "content": [{ "type": "text", "text": "Not logged in · Please run /login" }] },
    });
    let refused = json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Not logged in · Please run /login", "usage": {} });
    let mut typed = refused.clone();
    typed["api_error"] = "no_credential".into();
    for frames in [vec![advice, refused], vec![typed]] {
        let mut decoder = ClaudeDecoder::default();
        let events: Vec<EngineEvent> = frames
            .iter()
            .flat_map(|frame| feed(&mut decoder, frame).unwrap())
            .collect();
        let shown: Vec<&ItemKind> = events
            .iter()
            .filter_map(|event| {
                if let EngineEvent::Item { kind, .. } = event {
                    Some(kind)
                } else {
                    None
                }
            })
            .collect();
        assert!(
            matches!(
                shown.as_slice(),
                [ItemKind::Error {
                    kind: ErrorKind::SignedOut,
                    ..
                }]
            ),
            "{shown:?}"
        );
        assert_eq!(
            decoder.take_outcome().and_then(|outcome| outcome.retry()),
            Some(Retry::SignedOut)
        );
        assert_eq!(
            result(&mut decoder),
            Outcome::Done,
            "the next turn starts clean"
        );
    }
}
