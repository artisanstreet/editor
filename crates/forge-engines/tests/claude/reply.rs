use super::decoder::ClaudeDecoder;
use crate::EngineEvent;
use artisan_api::{ItemKind, Phase};
use serde_json::{Value, json};

fn says(id: &str, text: &str, then: &[Value], stop_reason: &str) -> String {
    let mut content = vec![json!({"type": "text", "text": text})];
    content.extend(then.iter().cloned());
    json!({
        "type": "assistant",
        "message": {"id": id, "stop_reason": stop_reason, "content": content},
    })
    .to_string()
}

fn replies(id: &str, text: &str) -> String {
    says(id, text, &[], "end_turn")
}

fn runs(id: &str, command: &str) -> Value {
    json!({"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}})
}

fn user_writes() -> String {
    json!({"type": "user", "isReplay": true, "message": {"content": "and this too"}}).to_string()
}

fn turn_ends() -> String {
    json!({"type": "result", "subtype": "success", "usage": {}}).to_string()
}

fn messages(decoder: &mut ClaudeDecoder, frames: &[String]) -> Vec<(String, String, Phase)> {
    let mut said = Vec::new();
    hear(decoder, frames, &mut said);
    said
}

fn hear(decoder: &mut ClaudeDecoder, frames: &[String], said: &mut Vec<(String, String, Phase)>) {
    for frame in frames {
        for event in decoder.feed(frame).unwrap() {
            if let EngineEvent::Superseded { key } = &event {
                let (.., phase) = said.iter_mut().find(|(known, ..)| known == key).unwrap();
                *phase = Phase::Commentary;
            }
            let EngineEvent::Item {
                key,
                kind: ItemKind::AssistantMessage { text, phase },
                ..
            } = event
            else {
                continue;
            };
            let text = text.inline().unwrap_or_default().to_owned();
            match said.iter_mut().find(|(known, ..)| *known == key) {
                Some(entry) => *entry = (key, text, phase),
                None => said.push((key, text, phase)),
            }
        }
    }
}

fn reply_shown(frames: &[String]) -> Vec<String> {
    messages(&mut ClaudeDecoder::default(), frames)
        .into_iter()
        .filter(|(_, text, phase)| *phase == Phase::Final && !text.is_empty())
        .map(|(_, text, _)| text)
        .collect()
}

const MARKER: &str = "[[artisan:final]]";

fn marked(text: &str) -> String {
    format!("{MARKER}\n{text}")
}

#[test]
fn the_marked_reply_stays_when_work_and_a_closing_remark_follow_it() {
    let shown = reply_shown(&[
        says("m1", "Looking.", &[runs("t1", "ls")], "tool_use"),
        says(
            "m2",
            &marked("The fix is in PR 15."),
            &[runs("t2", "git push")],
            "tool_use",
        ),
        replies("m3", "Done, pushed."),
        turn_ends(),
    ]);
    assert_eq!(shown, ["The fix is in PR 15."]);
}

#[test]
fn a_newly_marked_reply_replaces_what_earlier_turns_of_the_run_showed() {
    let shown = reply_shown(&[
        says("m1", "Building.", &[runs("t1", "make &")], "tool_use"),
        replies("m2", "The build is running.\n\nI'll report when it ends."),
        turn_ends(),
        replies("m3", &marked("The build passed, tests are next.")),
        turn_ends(),
        says("m4", "Checking.", &[runs("t2", "tail log")], "tool_use"),
        replies("m5", &marked("The build and the tests passed.")),
        turn_ends(),
    ]);
    assert_eq!(shown, ["The build and the tests passed."]);
}

#[test]
fn a_reply_the_user_answered_stays() {
    let shown = reply_shown(&[
        replies("m1", &marked("Which colour do you want?")),
        turn_ends(),
        user_writes(),
        says("m2", "Painting.", &[runs("t1", "paint")], "tool_use"),
        replies("m3", &marked("Painted it blue.")),
        turn_ends(),
    ]);
    assert_eq!(shown, ["Which colour do you want?", "Painted it blue."]);
}

#[test]
fn an_unmarked_answer_to_a_message_sent_mid_turn_is_shown() {
    let shown = reply_shown(&[
        says(
            "m1",
            &marked("The fix is in PR 15."),
            &[runs("t1", "git push")],
            "tool_use",
        ),
        user_writes(),
        replies("m2", "That is fixed too."),
        turn_ends(),
    ]);
    assert_eq!(shown, ["The fix is in PR 15.", "That is fixed too."]);
}

#[test]
fn a_turn_without_a_marker_shows_its_closing_message() {
    let shown = reply_shown(&[
        says("m1", "Looking.", &[runs("t1", "ls")], "tool_use"),
        says("m2", "Found it.", &[runs("t2", "make")], "tool_use"),
        replies("m3", "Fixed."),
        turn_ends(),
    ]);
    assert_eq!(shown, ["Fixed."]);
}

#[test]
fn a_marked_reply_that_continues_in_a_second_block_is_shown_whole() {
    let shown = reply_shown(&[
        says(
            "m1",
            &marked("The fix is in PR 15."),
            &[
                json!({"type": "thinking", "thinking": "Mention the tests."}),
                json!({"type": "text", "text": "The tests pass."}),
            ],
            "end_turn",
        ),
        turn_ends(),
    ]);
    assert_eq!(shown, ["The fix is in PR 15.", "The tests pass."]);
}

#[test]
fn a_subagents_report_reaches_its_row_without_the_marker() {
    let mut decoder = ClaudeDecoder::default();
    let spawn = json!({
        "type": "tool_use",
        "id": "t1",
        "name": "Agent",
        "input": {"description": "Audit", "prompt": "Audit it"},
    });
    decoder
        .feed(&says("m1", "Auditing.", &[spawn], "tool_use"))
        .unwrap();
    let report = json!({
        "type": "user",
        "message": {"content": [{
            "type": "tool_result",
            "tool_use_id": "t1",
            "content": marked("No problems found."),
        }]},
    });
    let results: Vec<String> = decoder
        .feed(&report.to_string())
        .unwrap()
        .into_iter()
        .filter_map(|event| {
            if let EngineEvent::Item {
                kind:
                    ItemKind::Agent {
                        result: Some(result),
                        ..
                    },
                ..
            } = event
            {
                result.inline().map(str::to_owned)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(results, ["No problems found."]);
}

fn messages_per_run(runs: &[&[String]]) -> Vec<Vec<(String, String, Phase)>> {
    let mut decoder = ClaudeDecoder::default();
    runs.iter()
        .map(|frames| {
            let said = messages(&mut decoder, frames);
            decoder
                .take_outcome()
                .expect("every run ends at its turn's result");
            decoder.start_next_run();
            said
        })
        .collect()
}

#[test]
fn each_woken_run_shows_only_its_own_reply() {
    let first = [
        says("m1", "Starting agents.", &[runs("t1", "spawn")], "tool_use"),
        replies("m2", "Five agents are researching."),
        turn_ends(),
    ];
    let second = [replies("m3", "Hydrology is back."), turn_ends()];
    let third = [replies("m4", "Ecology is in too."), turn_ends()];
    let runs = messages_per_run(&[&first, &second, &third]);
    assert_eq!(
        runs[1],
        [(
            "m3:0".to_owned(),
            "Hydrology is back.".to_owned(),
            Phase::Final
        )],
        "the second run repeated an earlier run's reply"
    );
    assert_eq!(
        runs[2],
        [(
            "m4:0".to_owned(),
            "Ecology is in too.".to_owned(),
            Phase::Final
        )],
        "the third run repeated an earlier run's reply"
    );
}

fn shown_after_waking(runs: &[&[String]]) -> Vec<String> {
    let mut decoder = ClaudeDecoder::default();
    let mut said = Vec::new();
    for frames in runs {
        hear(&mut decoder, frames, &mut said);
        decoder.start_next_run();
    }
    said.into_iter()
        .filter(|(.., phase)| *phase == Phase::Final)
        .map(|(_, text, _)| text)
        .collect()
}

#[test]
fn a_marked_reply_collapses_what_the_runs_before_its_wake_showed() {
    let shown = shown_after_waking(&[
        &[replies("m1", "The checks are running."), turn_ends()],
        &[replies("m2", "The deploy is running."), turn_ends()],
        &[replies("m3", &marked("It is live.")), turn_ends()],
    ]);
    assert_eq!(shown, ["It is live."]);
}

#[test]
fn a_message_sent_while_background_work_runs_keeps_the_reply_it_answers() {
    let shown = shown_after_waking(&[
        &[replies("m1", &marked("Which colour?")), turn_ends()],
        &[
            user_writes(),
            replies("m2", &marked("Painted it blue.")),
            turn_ends(),
        ],
    ]);
    assert_eq!(shown, ["Which colour?", "Painted it blue."]);
}
