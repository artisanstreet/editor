use crate::transcript::time;
use artisan_api::{Thread, ThreadId};
use forge_runs::{AgentInfo, AgentState, Hub};
use forge_store::{GrepPage, RecallIndex, RecallKind, SearchPage, Touch};
use std::fmt::Write as _;

pub(crate) fn models(models: &[artisan_api::Model]) -> Result<String, serde_json::Error> {
    Ok(format!(
        "Use effort, speed and variant ids exactly as listed. OpenCode reasoning choices use variant. \
         Defaults are default_effort, default_variant and speeds[].default. \
         context_window is the standard token count; context_windows[].override_tokens is the \
         value to request an alternate window. Omitted optional fields mean none are advertised.\n\n```json\n{}\n```\n\n",
        serde_json::to_string_pretty(models)?
    ))
}

const fn who(kind: RecallKind) -> &'static str {
    match kind {
        RecallKind::User => "You",
        RecallKind::Assistant => "Reply",
        RecallKind::Tool => "Tool",
        RecallKind::Agent => "Agent",
        RecallKind::Plan => "Plan",
        RecallKind::Question => "Question",
        RecallKind::Notice => "Note",
        RecallKind::Error => "Error",
        RecallKind::Image => "Image",
        RecallKind::Compaction => "Checkpoint",
    }
}

fn one_line(out: &mut String, text: &str) {
    let mut words = text.split_whitespace();
    if let Some(first) = words.next() {
        out.push_str(first);
        for word in words {
            out.push(' ');
            out.push_str(word);
        }
    }
}

fn title(title: Option<&str>) -> &str {
    title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or("Untitled thread")
}

const ROW_ALLOWANCE: usize = 128;

fn group<'a>(
    out: &mut String,
    last: &mut Option<&'a ThreadId>,
    thread: &'a ThreadId,
    name: Option<&str>,
) {
    if *last != Some(thread) {
        if !out.is_empty() {
            out.push('\n');
        }
        writeln!(out, "### {}\n", title(name)).expect("invariant: writing to a String cannot fail");
        *last = Some(thread);
    }
}

pub(crate) fn with_coverage(index: RecallIndex, answer: String) -> String {
    match index {
        RecallIndex::Built => answer,
        RecallIndex::Building => format!(
            "{answer}\n\nForge is still indexing older items for search, so some may be missing."
        ),
        RecallIndex::Incomplete => format!(
            "{answer}\n\nForge couldn't finish indexing older items for search, so some may be missing until it restarts."
        ),
    }
}

pub(crate) fn search(page: &SearchPage, continued: bool) -> String {
    let capacity = page
        .hits
        .iter()
        .map(|hit| ROW_ALLOWANCE + hit.snippet.len())
        .sum();
    let mut out = String::with_capacity(capacity);
    let mut last = None;
    for hit in &page.hits {
        group(
            &mut out,
            &mut last,
            &hit.thread_id,
            hit.thread_title.as_deref(),
        );
        write!(out, "- **{}**, {}: ", who(hit.kind), time(hit.created_at))
            .expect("invariant: writing to a String cannot fail");
        one_line(&mut out, &hit.snippet);
        writeln!(out, " `{}`", hit.item_id).expect("invariant: writing to a String cannot fail");
    }
    if !out.is_empty() {
        out.push('\n');
    }
    if let Some(next) = &page.next {
        writeln!(out, "More hits: call again with cursor {next}.\n")
            .expect("invariant: writing to a String cannot fail");
    } else if continued {
        out.push_str("No more hits.\n\n");
    }
    out.push_str("Read around a hit with thread_read and its item id.\n");
    out.shrink_to_fit();
    out
}

pub(crate) fn grep(page: &GrepPage) -> String {
    let capacity = page
        .matches
        .iter()
        .map(|found| {
            ROW_ALLOWANCE
                + found.text.len()
                + found
                    .before
                    .iter()
                    .chain(&found.after)
                    .map(|line| line.len() + 3)
                    .sum::<usize>()
        })
        .sum();
    let mut out = String::with_capacity(capacity);
    let mut last = None;
    for found in &page.matches {
        group(
            &mut out,
            &mut last,
            &found.thread_id,
            found.thread_title.as_deref(),
        );
        writeln!(
            out,
            "**{}**, {}, line {} `{}`\n",
            who(found.kind),
            time(found.created_at),
            found.line,
            found.item_id,
        )
        .expect("invariant: writing to a String cannot fail");
        for line in found.before.iter().chain([&found.text]).chain(&found.after) {
            writeln!(out, "> {line}").expect("invariant: writing to a String cannot fail");
        }
        out.push('\n');
    }
    if let Some(next) = page.next {
        writeln!(out, "More matches: call again with cursor {next}.")
            .expect("invariant: writing to a String cannot fail");
    }
    out.truncate(out.trim_end().len());
    out.shrink_to_fit();
    out
}

pub(crate) fn touches(touches: &[Touch]) -> String {
    let capacity = touches
        .iter()
        .map(|touch| ROW_ALLOWANCE + touch.path.len())
        .sum();
    let mut out = String::with_capacity(capacity);
    let mut last = None;
    for touch in touches {
        group(
            &mut out,
            &mut last,
            &touch.thread_id,
            touch.thread_title.as_deref(),
        );
        let verb = match touch.op.as_str() {
            "read" => "Read",
            "create" => "Created",
            "delete" => "Deleted",
            _ => "Edited",
        };
        writeln!(
            out,
            "- {verb} `{}`, {} `{}`",
            touch.path,
            time(touch.created_at),
            touch.item_id
        )
        .expect("invariant: writing to a String cannot fail");
    }
    out.shrink_to_fit();
    out
}

pub(crate) fn thread(hub: &Hub, thread: &Thread) -> String {
    let mut states = Vec::new();
    if hub.is_live(&thread.id) {
        states.push("working");
    }
    if thread.is_unread() {
        states.push("unread");
    }
    if thread.archived {
        states.push("archived");
    }
    if thread.spawned_by.is_some() {
        states.push("agent");
    }
    format!(
        "**{}** · {}{}{} `{}`",
        title(thread.title.as_deref()),
        thread.config.engine.display_name(),
        thread
            .config
            .model
            .as_deref()
            .map_or_default(|model| format!(" ({model})")),
        if states.is_empty() {
            String::new()
        } else {
            format!(" · {}", states.join(", "))
        },
        thread.id,
    )
}

pub(crate) fn warnings(out: &mut String, warnings: &[String]) {
    for warning in warnings {
        writeln!(out, "\nNote: {warning}").expect("invariant: writing to a String cannot fail");
    }
}

pub(crate) fn agent(info: &AgentInfo) -> String {
    agents(std::slice::from_ref(info))
}

fn append_agent(out: &mut String, info: &AgentInfo, reply: Option<&str>) -> std::fmt::Result {
    let state = match info.state {
        AgentState::Working => "working",
        AgentState::WaitingForUser => "waiting for the user",
        AgentState::Done => "done",
        AgentState::Failed => "failed",
        AgentState::Cancelled => "stopped",
    };
    let reasoning = if info.harness == artisan_api::EngineId::OpenCode {
        info.variant.as_deref()
    } else {
        info.effort.as_deref()
    };
    write!(out, "**{}** · {}", info.task, info.harness.display_name())?;
    match (info.model.as_deref(), reasoning) {
        (Some(model), Some(level)) => write!(out, " ({model}, {level})")?,
        (Some(value), None) | (None, Some(value)) => write!(out, " ({value})")?,
        (None, None) => {}
    }
    if let Some(machine) = &info.machine {
        write!(out, " on {}", machine.label)?;
    }
    writeln!(out, " · {state} `{}`", info.agent)?;
    if let Some(error) = &info.error {
        writeln!(out, "\nError: {error}")?;
    }
    if let Some(reply) = reply {
        writeln!(out, "\n{reply}")?;
    }
    warnings(out, &info.warnings);
    Ok(())
}

pub(crate) fn agents(infos: &[AgentInfo]) -> String {
    const HEADER_ALLOWANCE: usize = 128;
    let rows: Vec<_> = infos
        .iter()
        .map(|info| (info, info.result.as_deref().map(str::trim)))
        .collect();
    let capacity = rows
        .iter()
        .map(|(info, reply)| {
            HEADER_ALLOWANCE
                + info.task.len()
                + info.model.as_ref().map_or(0, String::len)
                + info.machine.as_ref().map_or(0, |remote| remote.label.len())
                + info.error.as_ref().map_or(0, String::len)
                + reply.map_or(0, str::len)
                + info.warnings.iter().map(String::len).sum::<usize>()
        })
        .sum();
    let mut out = String::with_capacity(capacity);
    for (info, reply) in rows {
        if !out.is_empty() {
            out.push_str("\n---\n\n");
        }
        append_agent(&mut out, info, reply).expect("invariant: writing to a String cannot fail");
    }
    out
}

pub(crate) fn cell(text: &str) -> String {
    let mut out = String::new();
    one_line(&mut out, text);
    if out.contains('|') {
        out.replace('|', "\\|")
    } else {
        out
    }
}

#[cfg(test)]
#[path = "../tests/format/unit.rs"]
mod tests;
