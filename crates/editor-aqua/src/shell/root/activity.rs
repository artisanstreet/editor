use crate::core::{HostId, HostInstance, Screen};
use crate::shell::host::Shell;
use crate::ui::{
    dialog::{Dialog, DialogHost},
    kit::{Space, Spaced, TextRole},
    local_time,
};
use aqua_ui::element::{Container, Element};
use artisan_api::{ItemKind, Phase, ProjectId, RunStatus, Status, ToolKind};
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
pub(super) enum Activity {
    #[default]
    Closed,
    Requested(HostId, HostInstance),
    Showing(HostId, HostInstance, DialogHost, Rc<Cell<bool>>),
}

fn action(kind: &ItemKind) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        ItemKind::Tool { tool, .. } => match tool {
            ToolKind::Read { .. } => ("Reading a file", "Read a file"),
            ToolKind::Edit { .. } => ("Editing files", "Edited files"),
            ToolKind::Search { .. } => ("Searching the project", "Searched the project"),
            ToolKind::Shell { .. } => ("Running a command", "Ran a command"),
            ToolKind::WebFetch { .. } => ("Reading a web page", "Read a web page"),
            ToolKind::WebSearch { .. } => ("Searching the web", "Searched the web"),
            ToolKind::ViewImage { .. } => ("Viewing an image", "Viewed an image"),
            ToolKind::AgentMessage { .. } => {
                ("Exchanging a task update", "Exchanged a task update")
            }
            ToolKind::Agents { .. } => ("Checking delegated work", "Checked delegated work"),
            ToolKind::Workflow { .. } => ("Running a workflow", "Ran a workflow"),
            ToolKind::Mcp { .. } | ToolKind::Other { .. } => ("Using a tool", "Used a tool"),
        },
        ItemKind::Agent { .. } => ("Delegated work is in progress", "Delegated work finished"),
        ItemKind::Question { .. } => ("Asking for input", "Asked for input"),
        ItemKind::Plan { .. } => ("Updating the plan", "Updated the plan"),
        ItemKind::Image { .. } => ("Sharing an image", "Shared an image"),
        ItemKind::AssistantMessage {
            phase: Phase::Final,
            ..
        } => ("Replying", "Sent a reply"),
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage {
            phase: Phase::Commentary,
            ..
        }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => return None,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "collects one sorted list from messages, runs and delegated tasks"
)]
fn content(shell: &Shell, id: &HostId, instance: HostInstance) -> Option<Element> {
    let Screen::Thread { host, thread } = shell.core.screen() else {
        return None;
    };
    if host != id || thread != &ProjectId::scratch().conversation() || !shell.core.daemon_enabled()
    {
        return None;
    }
    shell.core.host_if_instance(id, instance)?;
    let conversation = &shell.entry.workspace()?.conversation;
    if !conversation.host_is_current(&shell.core)
        || !conversation
            .open
            .as_ref()
            .is_some_and(|(h, t)| h == id && t == thread)
    {
        return None;
    }
    let mut entries = Vec::new();
    let mut remote = std::collections::HashSet::new();
    if let Some(view) = &conversation.view {
        for item in view
            .items
            .values()
            .filter(|item| item.thread_id == *thread && item.parent_id.is_none())
        {
            if let ItemKind::Agent {
                machine: Some(target),
                thread: Some(child),
                ..
            } = &item.kind
            {
                remote.insert((&target.id, child));
            }
            if let Some((label, done)) = action(&item.kind) {
                let state = match item.status {
                    Status::Running => label,
                    Status::AwaitingUser => "Needs your input",
                    Status::Done => done,
                    Status::Failed => "Failed",
                    Status::Declined => "Declined",
                    Status::Cancelled => "Cancelled",
                };
                let description = match item.status {
                    Status::Running | Status::Done => state.to_owned(),
                    Status::AwaitingUser
                    | Status::Cancelled
                    | Status::Declined
                    | Status::Failed => format!("{label} — {state}"),
                };
                entries.push((
                    if item.status.is_terminal() {
                        item.updated_at
                    } else {
                        item.created_at
                    },
                    description,
                ));
            }
        }
        for run in view.runs.values().filter(|run| run.thread_id == *thread) {
            entries.push((run.started_at, "Started working on your message".to_owned()));
            if let Some(at) = run.ended_at() {
                entries.push((at, outcome(run.status()).to_owned()));
            }
        }
    }
    for (_, machine) in shell
        .core
        .hosts()
        .filter(|(_, machine)| machine.switch(crate::core::HostSwitch::Daemon))
    {
        for task in machine.threads.values().filter(|task| {
            task.is_drone()
                && task.parent_thread_id.as_ref() == Some(thread)
                && !task.archived
                && (&machine.id == id || remote.contains(&(&machine.id.0, &task.id)))
        }) {
            let Some(project) = machine
                .projects
                .get(&task.project_id)
                .filter(|project| !project.removed)
            else {
                continue;
            };
            entries.push((
                task.created_at,
                format!("Delegated a task in {}", project.name),
            ));
            let update = if machine.is_waiting(&task.id) {
                "Needs your input"
            } else if machine.is_working(&task.id) {
                "In progress"
            } else if let Some(run) = machine.runs.get(&task.id) {
                outcome(run.status())
            } else {
                continue;
            };
            let at = machine
                .runs
                .get(&task.id)
                .and_then(artisan_api::Run::ended_at)
                .unwrap_or(task.activity_at);
            entries.push((at, format!("{} — {update}", project.name)));
        }
    }
    entries.sort_by_key(|(at, _)| *at);
    let theme = shell.preferences.theme();
    let mut rows = Container::column().spaced(Space::S12);
    if conversation.load_error.is_some() {
        rows = rows.child(
            TextRole::Label
                .text(&theme, "Some activity could not be loaded.")
                .build(),
        );
    } else if entries.is_empty() {
        rows = rows.child(
            TextRole::Label
                .text(&theme, "No recent activity in this chat.")
                .build(),
        );
    }
    for (at, label) in entries {
        let time = local_time::time_and_date(at).unwrap_or_else(|| "Time unavailable".to_owned());
        rows = rows.child(
            Container::column()
                .spaced(Space::S4)
                .child(
                    TextRole::Caption
                        .text(&theme, time)
                        .hsl_color(theme.colors.text_muted.to_reference_text_color())
                        .build(),
                )
                .child(TextRole::Label.text(&theme, label).wrap(true).build())
                .build(),
        );
    }
    Some(rows.build())
}

fn outcome(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Running => "In progress",
        RunStatus::Done => "Finished the task",
        RunStatus::Failed => "The task failed",
        RunStatus::Refused => "The task was refused",
        RunStatus::Cancelled => "The task was cancelled",
        RunStatus::Interrupted => "The task was interrupted",
    }
}

impl Activity {
    pub(super) fn sync(&mut self, ui: &mut aqua::UiApp) -> bool {
        if let Self::Showing(_, _, dialog, closed) = self
            && (closed.get() || !dialog.is_open(ui))
        {
            self.close(ui);
            return true;
        }
        false
    }

    pub(super) fn close(&mut self, ui: &mut aqua::UiApp) {
        if let Self::Showing(_, _, dialog, _) = std::mem::take(self) {
            dialog.dispose(ui);
        }
    }

    pub(super) fn mount(&mut self, shell: &mut Shell, ui: &mut aqua::UiApp) {
        let (host, instance) = match self {
            Self::Closed => return,
            Self::Requested(host, instance) | Self::Showing(host, instance, ..) => {
                (host, *instance)
            }
        };
        let Some(body) = content(shell, host, instance) else {
            self.close(ui);
            return;
        };
        if let Some(workspace) = shell.entry.workspace_mut() {
            workspace.conversation.load_activity(&shell.core);
        }
        let theme = shell.preferences.theme();
        match self {
            Self::Showing(_, _, dialog, _) => {
                dialog.set_theme(theme);
                if let Err(error) = dialog.refresh_content(ui, body) {
                    tracing::warn!(error=%diagnostics::chain(&error),"refreshing assistant activity");
                    self.close(ui);
                }
            }
            Self::Requested(id, _) => {
                let Some(owner) = ui.find_debug_selector("workspace-root") else {
                    return;
                };
                let closed = Rc::new(Cell::new(false));
                let dismiss = Rc::clone(&closed);
                let dialog = Dialog::new("assistant-activity", theme, "Chat activity", body)
                    .on_dismiss(move |_| dismiss.set(true));
                match DialogHost::open(ui, owner, dialog) {
                    Ok(dialog) => *self = Self::Showing(id.clone(), instance, dialog, closed),
                    Err(error) => {
                        tracing::warn!(%id,error=%diagnostics::chain(&error),"opening assistant activity");
                        *self = Self::Closed;
                    }
                }
            }
            Self::Closed => unreachable!("invariant: closed activity has no content"),
        }
    }
}
