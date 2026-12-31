use crate::{EngineEvent, LiveKind};
use serde_json::Value;
use std::path::Path;

pub(crate) fn read(provider: &str, case: &str) -> String {
    read_path(
        &test_support::executable::package_dir()
            .join(format!("transcripts/{provider}/{case}.jsonl")),
    )
}
pub(crate) fn read_path(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}

pub(crate) fn parse(transcript: &str) -> (Vec<&str>, Vec<Value>) {
    let lines: Vec<&str> = transcript
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let parsed: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap_or(Value::Null))
        .collect();
    (lines, parsed)
}

pub(crate) fn merge_live(previous: &mut EngineEvent, current: &EngineEvent) -> bool {
    if let EngineEvent::Live {
        target,
        text,
        append,
    } = current
        && let EngineEvent::Live {
            target: last_target,
            text: last_text,
            append: last_append,
        } = previous
        && last_target == target
        && *target != LiveKind::Status
        && (*append && *last_append
            || !*append && !*last_append && !text.is_empty() && !last_text.is_empty())
    {
        if *append {
            last_text.push_str(text);
        } else {
            last_text.clone_from(text);
        }
        return true;
    }
    false
}
