#![expect(
    clippy::unneeded_field_pattern,
    reason = "every field is named so a new field must be fitted or waived here before it compiles"
)]

use artisan_api::{
    Approval, ApprovalRequest, Collection, FileChange, FileOp, ItemKind, ModelSwitch, NamedModel,
    NoticeKind, Question, QuestionAnswer, QuestionOption, Sender, ToolKind,
};
use forge_store::{MAX_FIELD_BYTES, MAX_FIELD_ENTRIES, MAX_TITLE_BYTES};

const ELLIPSIS: char = '…';
const ADDRESS_BYTES: usize = 1024;

pub(crate) fn thread_title(title: &mut String) {
    shorten(title, MAX_TITLE_BYTES);
}

pub(crate) fn item(kind: &mut ItemKind) {
    match kind {
        ItemKind::UserMessage {
            text: _,
            images,
            steer: _,
            from_agent: _,
            sender,
        } => {
            images.truncate(MAX_FIELD_ENTRIES);
            if let Some(sender) = sender {
                fit_sender(sender);
            }
        }
        ItemKind::AssistantMessage { text: _, phase: _ }
        | ItemKind::Image {
            blob: _,
            caption: _,
            source: _,
        }
        | ItemKind::Error {
            kind: _,
            message: _,
            retryable: _,
        } => {}
        ItemKind::Tool {
            tool,
            title,
            output: _,
            exit_code: _,
            approval,
        } => {
            optional(title);
            self::tool(tool);
            if let Some(approval) = approval {
                self::approval(approval);
            }
        }
        ItemKind::Agent {
            name,
            description: _,
            prompt: _,
            agent_id,
            context_used: _,
            model,
            background: _,
            result: _,
            label,
            engine: _,
            thread: _,
            machine,
        } => {
            optional(name);
            optional(agent_id);
            optional(model);
            optional(label);
            if let Some(machine) = machine {
                shorten(&mut machine.label, MAX_FIELD_BYTES);
            }
        }
        ItemKind::Question {
            blocking: _,
            questions,
            answers,
            answer_text: _,
        } => {
            records(questions, question);
            if let Some(answers) = answers {
                records(answers, |answer| {
                    if let Some(answer) = answer {
                        self::answer(answer);
                    }
                });
            }
        }
        ItemKind::Plan {
            steps: _,
            proposal: _,
            approval,
        } => {
            if let Some(approval) = approval {
                self::approval(approval);
            }
        }
        ItemKind::Compaction {
            summary: _,
            tokens_before: _,
            tokens_after: _,
            switch,
        } => {
            if let Some(ModelSwitch { from, to }) = switch {
                named_model(from);
                named_model(to);
            }
        }
        ItemKind::Notice { kind, text: _ } => notice(kind),
    }
}

fn notice(kind: &mut NoticeKind) {
    match kind {
        NoticeKind::Goal { state } => shorten(state, MAX_FIELD_BYTES),
        NoticeKind::Reroute {
            model,
            from,
            reason,
        } => {
            shorten(model, MAX_FIELD_BYTES);
            for field in [from, reason].into_iter().flatten() {
                shorten(field, MAX_FIELD_BYTES);
            }
        }
        NoticeKind::McpServers { servers } => {
            servers.truncate(MAX_FIELD_ENTRIES);
            for server in servers {
                shorten(&mut server.name, MAX_FIELD_BYTES);
            }
        }
        NoticeKind::Safety
        | NoticeKind::DiskLow { .. }
        | NoticeKind::ImageUnavailable
        | NoticeKind::UnsupportedInput
        | NoticeKind::ProviderWarning
        | NoticeKind::Info
        | NoticeKind::YouShouldKnow { heads_up: _ } => {}
    }
}

fn tool(tool: &mut ToolKind) {
    match tool {
        ToolKind::AgentMessage {
            recipient,
            target: _,
            summary: _,
            text: _,
            direction: _,
        } => shorten(recipient, MAX_FIELD_BYTES),
        ToolKind::Agents {
            action: _,
            addresses,
            targets,
        } => {
            self::addresses(addresses);
            targets.truncate(MAX_FIELD_ENTRIES);
        }
        ToolKind::Shell {
            command: _,
            cwd,
            background: _,
            watch: _,
        } => optional(cwd),
        ToolKind::Read { path, range: _ } | ToolKind::ViewImage { path } => {
            shorten(path, MAX_FIELD_BYTES);
        }
        ToolKind::Edit { changes } => records(changes, change),
        ToolKind::Search {
            pattern,
            path,
            mode: _,
        } => {
            shorten(pattern, MAX_FIELD_BYTES);
            optional(path);
        }
        ToolKind::WebFetch { url } => shorten(url, MAX_FIELD_BYTES),
        ToolKind::WebSearch { query } => shorten(query, MAX_FIELD_BYTES),
        ToolKind::Mcp {
            server,
            tool,
            input: _,
        } => {
            shorten(server, MAX_FIELD_BYTES);
            shorten(tool, MAX_FIELD_BYTES);
        }
        ToolKind::Workflow {
            name,
            input: _,
            progress,
        } => {
            optional(name);
            if let Some(progress) = progress {
                for phase in &mut progress.phases {
                    shorten(&mut phase.title, MAX_FIELD_BYTES);
                    for agent in &mut phase.agents {
                        shorten(&mut agent.label, MAX_FIELD_BYTES);
                    }
                }
                for agent in &mut progress.unphased {
                    shorten(&mut agent.label, MAX_FIELD_BYTES);
                }
            }
        }
        ToolKind::Other { name, input: _ } => shorten(name, MAX_FIELD_BYTES),
    }
}

fn approval(approval: &mut Approval) {
    let Approval {
        request,
        reason: _,
        options,
        decision: _,
    } = approval;
    options.truncate(MAX_FIELD_ENTRIES);
    match request {
        ApprovalRequest::Command { command: _, cwd } => optional(cwd),
        ApprovalRequest::FileChange | ApprovalRequest::Action { description: _ } => {}
    }
}

fn change(change: &mut FileChange) {
    let FileChange { path, op, diff: _ } = change;
    shorten(path, MAX_FIELD_BYTES);
    match op {
        FileOp::Move { from } => shorten(from, MAX_FIELD_BYTES),
        FileOp::Add | FileOp::Modify | FileOp::Delete => {}
    }
}

fn question(question: &mut Question) {
    let Question {
        id,
        header,
        text: _,
        multi_select: _,
        options,
    } = question;
    shorten(id, MAX_FIELD_BYTES);
    optional(header);
    records(options, |option| {
        let QuestionOption {
            id,
            label,
            description: _,
        } = option;
        shorten(id, MAX_FIELD_BYTES);
        shorten(label, MAX_FIELD_BYTES);
    });
}

fn answer(answer: &mut QuestionAnswer) {
    match answer {
        QuestionAnswer::Choices { ids } => records(ids, |id| shorten(id, MAX_FIELD_BYTES)),
        QuestionAnswer::Text { text: _ } => {}
    }
}

fn named_model(model: &mut NamedModel) {
    let NamedModel { engine: _, name } = model;
    shorten(name, MAX_FIELD_BYTES);
}

fn records<T>(collection: &mut Collection<T>, fit: impl FnMut(&mut T)) {
    if let Some(records) = collection.inline_mut() {
        records.iter_mut().for_each(fit);
    }
}

fn addresses(values: &mut Vec<String>) {
    values.truncate(MAX_FIELD_ENTRIES);
    for value in values {
        shorten(value, ADDRESS_BYTES);
    }
}

fn fit_sender(sender: &mut Sender) {
    let Sender {
        thread: _,
        engine: _,
        title,
        machine,
    } = sender;
    optional(title);
    if let Some(machine) = machine {
        shorten(&mut machine.label, MAX_FIELD_BYTES);
    }
}

fn optional(value: &mut Option<String>) {
    if let Some(value) = value {
        shorten(value, MAX_FIELD_BYTES);
    }
}

fn shorten(value: &mut String, limit: usize) {
    if value.len() <= limit {
        return;
    }
    let mut end = limit - ELLIPSIS.len_utf8();
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
    value.push(ELLIPSIS);
}
