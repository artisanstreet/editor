use serde_json::Value;
use similar::{DiffOp, DiffableStr as _, TextDiff, udiff::UnifiedHunkHeader};
use std::collections::HashSet;

pub(crate) fn diff(old: &str, new: &str) -> String {
    if old == new {
        return String::new();
    }
    let before = old.tokenize_lines();
    let after = new.tokenize_lines();
    if share_line(&before, &after) {
        return TextDiff::configure()
            .newline_terminated(true)
            .diff_slices(&before, &after)
            .unified_diff()
            .to_string();
    }

    let replacement = DiffOp::Replace {
        old_index: 0,
        old_len: before.len(),
        new_index: 0,
        new_len: after.len(),
    };
    let mut patch = format!("{}\n", UnifiedHunkHeader::new(&[replacement]));
    patch.reserve(old.len() + new.len() + before.len() + after.len());
    for (mark, lines) in [('-', before), ('+', after)] {
        for line in &lines {
            patch.push(mark);
            patch.push_str(line);
        }
        if lines.last().is_some_and(|line| !line.ends_with_newline()) {
            patch.push_str("\n\\ No newline at end of file\n");
        }
    }
    patch
}

fn share_line(before: &[&str], after: &[&str]) -> bool {
    if before.is_empty() || after.is_empty() {
        return false;
    }
    if let ([line], lines) | (lines, [line]) = (before, after) {
        return lines.contains(line);
    }
    let mut removed = HashSet::new();
    let mut added = HashSet::new();
    for (&left, &right) in before.iter().zip(after) {
        if left == right || added.contains(left) || removed.contains(right) {
            return true;
        }
        removed.insert(left);
        added.insert(right);
    }
    before
        .iter()
        .skip(after.len())
        .any(|line| added.contains(*line))
        || after
            .iter()
            .skip(before.len())
            .any(|line| removed.contains(*line))
}

pub(crate) fn content_text(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        Value::Object(block) => block.get("text").and_then(Value::as_str).map(str::to_owned),
        Value::Null | Value::Bool(_) | Value::Number(_) => None,
    }
}
