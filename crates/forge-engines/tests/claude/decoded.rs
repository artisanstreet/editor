use super::ClaudeDecoder;
use crate::{EngineEvent, LiveKind, Outcome, Retry};
use artisan_api::{Answer, ItemId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Hear(usize),
    Frame(String),
    Answer {
        key: String,
        answer: Answer,
    },
    Replay {
        steer: Option<String>,
        content: Value,
    },
    AskTitle(String),
    GiveUpTitle,
    Compact,
    Interrupt,
    SeeResult,
    TakeOutcome,
    NextRun,
    Succeed,
    Finish,
}

fn live(target: &LiveKind) -> Value {
    match target {
        LiveKind::Text { key } => json!({ "text": key }),
        LiveKind::Shell { key } => json!({ "shell": key }),
        LiveKind::Progress { key } => json!({ "progress": key }),
        LiveKind::Reasoning => json!("reasoning"),
        LiveKind::Narration => json!("narration"),
        LiveKind::Status => json!("status"),
    }
}

fn event(event: &EngineEvent) -> Value {
    match event {
        EngineEvent::Session { id } => json!({ "session": id }),
        EngineEvent::Model { id } => json!({ "model": id }),
        EngineEvent::Title { title } => json!({ "title": title }),
        EngineEvent::Item {
            key,
            parent,
            status,
            kind,
        } => {
            json!({ "item": { "key": key, "parent": parent, "status": status, "kind": kind } })
        }
        EngineEvent::Status { key, status } => {
            json!({ "status": { "key": key, "status": status } })
        }
        EngineEvent::Live {
            target,
            text,
            append,
        } => json!({ "live": { "target": live(target), "text": text, "append": append } }),
        EngineEvent::Usage(usage) => json!({ "usage": usage }),
        EngineEvent::McpServers(issues) => json!({ "mcp_servers": issues }),
        EngineEvent::InputAccepted { id } => json!({ "input_accepted": id }),
        EngineEvent::SessionGone
        | EngineEvent::Image { .. }
        | EngineEvent::Commands(_)
        | EngineEvent::Parked { .. } => panic!("the Claude decoder never sends {event:?}"),
    }
}

fn outcome(outcome: &Outcome) -> Value {
    match outcome {
        Outcome::Done => json!("done"),
        Outcome::Cancelled => json!("cancelled"),
        Outcome::Refused => json!("refused"),
        Outcome::Failed(failure) => json!({ "failed": {
            "message": failure.message,
            "retry": failure.retry.map(|retry| match retry {
                Retry::Overloaded => json!("overloaded"),
                Retry::SignedOut => json!("signed_out"),
                Retry::UsageLimit { resets_at } => json!({ "usage_limit": resets_at }),
            }),
        } }),
    }
}

const fn failure(error: &super::DecodeError) -> &'static str {
    match error {
        super::DecodeError::Json(_) => "json",
        super::DecodeError::NotObject => "not_object",
        super::DecodeError::NoType => "no_type",
        super::DecodeError::NoMessageId => "no_message_id",
        super::DecodeError::Background(_) => "background",
        super::DecodeError::Fallback(_) => "fallback",
        super::DecodeError::McpServers(_) => "mcp_servers",
        super::DecodeError::WorkflowProgress { .. } => "workflow_progress",
    }
}

fn take(decoder: &mut ClaudeDecoder, step: &Step, transcript: &[&str]) -> Value {
    let mut result = Value::Null;
    let heard = match step {
        Step::Hear(line) => decoder.feed(transcript[*line]),
        Step::Frame(line) => decoder.feed(line),
        Step::Answer { key, answer } => Ok(decoder.answer(key, answer)),
        Step::Finish => Ok(decoder.finish()),
        Step::Compact => Ok(decoder.start_compaction().into_iter().collect()),
        Step::Replay { steer, content } => {
            decoder.expect_replay(
                steer.clone().map(ItemId::from),
                &json!({ "message": { "content": content } }),
            );
            Ok(Vec::new())
        }
        Step::AskTitle(text) => {
            result = decoder.title_request(text);
            Ok(Vec::new())
        }
        Step::GiveUpTitle => {
            decoder.finish_title();
            Ok(Vec::new())
        }
        Step::Interrupt => {
            if let Some(request) = decoder.tool_interrupt() {
                decoder.interrupt_sent();
                result = request;
            }
            Ok(Vec::new())
        }
        Step::SeeResult => {
            result = json!(decoder.take_result_seen());
            Ok(Vec::new())
        }
        Step::TakeOutcome => {
            result = decoder.take_outcome().as_ref().map_or(Value::Null, outcome);
            Ok(Vec::new())
        }
        Step::NextRun => {
            decoder.start_next_run();
            Ok(Vec::new())
        }
        Step::Succeed => {
            *decoder = decoder.succeeded();
            Ok(Vec::new())
        }
    };
    let (events, failed) = match &heard {
        Ok(events) => (events.iter().map(event).collect(), Value::Null),
        Err(error) => (Vec::new(), json!(failure(error))),
    };
    json!({
        "step": step,
        "events": events,
        "failed": failed,
        "result": result,
        "replies": decoder.take_replies(),
        "standing": {
            "session": decoder.session(),
            "in_turn": decoder.in_turn(),
            "result_arrived": decoder.result_arrived(),
            "background": decoder.background_running(),
            "steering": decoder.steering(),
            "titling": decoder.titling(),
            "titled": decoder.titled(),
            "live": decoder.live_keys(),
        },
    })
}

fn played(steps: &[Step], transcript: &[&str]) -> String {
    let mut decoder = ClaudeDecoder::default();
    steps
        .iter()
        .flat_map(|step| {
            [
                take(&mut decoder, step, transcript).to_string(),
                "\n".to_owned(),
            ]
        })
        .collect()
}

fn session(transcript: &[&str]) -> Vec<Step> {
    let mut steps = Vec::new();
    if transcript
        .iter()
        .any(|line| line.contains("\"artisan-title\""))
    {
        steps.push(Step::AskTitle("first message".to_owned()));
    }
    let mut prompts = 0;
    for (index, line) in transcript.iter().enumerate() {
        if line.contains("\"isReplay\":true") {
            prompts += 1;
            let frame: Value = serde_json::from_str(line).expect("a replay line is JSON");
            steps.push(Step::Replay {
                steer: (prompts > 1).then(|| format!("steer-{prompts}")),
                content: frame["message"]["content"].clone(),
            });
        }
        steps.push(Step::Hear(index));
    }
    steps.extend([Step::Finish, Step::TakeOutcome]);
    steps
}

fn files(folder: &Path, extension: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .unwrap_or_else(|error| panic!("reading {}: {error}", folder.display()))
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|found| found == extension))
        .collect();
    found.sort();
    found
}

#[test]
fn the_heron_decoder_is_compared_with_what_this_one_says() {
    let package = test_support::executable::package_dir();
    let update = std::env::var_os("UPDATE_DECODED").is_some();
    let transcripts = files(&package.join("transcripts/claude"), "jsonl");
    assert!(!transcripts.is_empty());
    for path in transcripts {
        let text = crate::transcript_tests::read_path(&path);
        let lines: Vec<&str> = text.lines().collect();
        let said = played(&session(&lines), &lines);
        let expected = package
            .join("tests/claude/decoded")
            .join(path.file_name().expect("a transcript has a name"));
        if update {
            std::fs::write(&expected, &said).expect("write what the decoder said");
        }
        assert!(
            crate::transcript_tests::read_path(&expected) == said,
            "{} changed: rerun with UPDATE_DECODED=1, then bring heron/src/claude along",
            expected.display()
        );
    }
}

#[test]
fn made_up_sessions_are_played_for_the_heron_decoder() {
    let Some(folder) = std::env::var_os("MADE_UP_SESSIONS").map(PathBuf::from) else {
        return;
    };
    for path in files(&folder, "steps") {
        let steps: Vec<Step> = crate::transcript_tests::read_path(&path)
            .lines()
            .map(|line| {
                serde_json::from_str(line).unwrap_or_else(|error| panic!("{line}: {error}"))
            })
            .collect();
        std::fs::write(path.with_extension("said"), played(&steps, &[]))
            .expect("write what the decoder said");
    }
}
