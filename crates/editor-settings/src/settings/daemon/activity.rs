use super::controls::{Group, Panel, Setting, row};
use super::{Action, Emit, HostData, Manage, SettingsController, project_name, workspace};
use crate::settings::ui;
use artisan_api::daemon::{
    board::{Condition, Detail, Tokens},
    control::WatchRequest,
};
use artisan_api::{ThreadId, Timestamp};
use editor_core::Core;
use editor_ui::{local_time, theme::ArtisanTheme};

fn date(at: Timestamp) -> String {
    local_time::date_and_time(at).unwrap_or_else(|| "Time unavailable".to_owned())
}

fn inspect(panel: &Panel<'_>, key: String, id: &ThreadId) -> aqua_ui::element::Element {
    panel.button(
        key,
        "Open",
        Action::Inspect(panel.host.id.clone(), id.clone()),
    )
}

fn work(panel: &Panel<'_>) -> Vec<Group> {
    let host = panel.host;
    let scope = panel.form.scope.as_ref();
    let mut threads = host
        .threads
        .values()
        .filter(|thread| {
            scope.is_none_or(|id| id == &thread.project_id)
                && (host.is_waiting(&thread.id)
                    || host.is_working(&thread.id)
                    || host.has_background_work(&thread.id))
        })
        .collect::<Vec<_>>();
    threads.sort_by_key(|thread| {
        (
            !host.is_waiting(&thread.id),
            std::cmp::Reverse(thread.updated_at),
        )
    });
    let mut rows = vec![panel.scope("daemon-activity-scope")];
    if threads.is_empty() {
        rows.push(row("No active tasks", "", None));
    }
    for thread in threads {
        let state = if host.is_waiting(&thread.id) {
            "Needs you"
        } else {
            "Working"
        };
        let name = project_name(host, &thread.project_id);
        let detail = thread.title.as_deref().unwrap_or("Conversation");
        rows.push(row(
            format!("{name} · {state}"),
            detail,
            Some(inspect(
                panel,
                format!("daemon-active-{}", thread.id),
                &thread.id,
            )),
        ));
    }
    vec![Group::rows("Running now", rows)]
}

fn watches(panel: &Panel<'_>) -> Group {
    let mut rows = Vec::new();
    let host = panel.host;
    let project = panel.form.project();
    let watches = &host.settings.daemon_board().watches;
    for (id, watch) in watches {
        if !project.is_scratch() && project != watch.project {
            continue;
        }
        let remove = Action::Manage(Manage::Watch {
            project: watch.project.clone(),
            request: WatchRequest::Remove { id: id.clone() },
        });
        let label = match watch.condition {
            Condition::Reminder { at } => format!("Reminder · {}", date(at)),
            Condition::Tests => "Tests".into(),
            Condition::Checks => "Checks".into(),
            Condition::Reviews => "Reviews".into(),
        };
        let name = project_name(host, &watch.project);
        rows.push(row(
            format!("{name} · {label}"),
            &watch.purpose,
            Some(panel.button(format!("daemon-watch-{id}"), "Remove", remove)),
        ));
    }
    if project.is_scratch() {
        rows.push(row(
            "Add a watch",
            "Choose a project above to watch development events, or ask in chat for a reminder.",
            None,
        ));
    } else {
        for (key, purpose, condition) in [
            ("tests", "Tell me when local tests fail", Condition::Tests),
            (
                "checks",
                "Watch GitHub checks on the current branch",
                Condition::Checks,
            ),
            (
                "reviews",
                "Watch for requested changes on GitHub",
                Condition::Reviews,
            ),
        ] {
            if watches
                .values()
                .any(|watch| watch.project == project && watch.condition == condition)
            {
                continue;
            }
            let detail = if matches!(condition, Condition::Tests) {
                "Test commands run in Editor."
            } else {
                "Requires a signed-in GitHub CLI on this computer."
            };
            let add = Action::Manage(Manage::Watch {
                project: project.clone(),
                request: WatchRequest::Add {
                    purpose: purpose.to_owned(),
                    condition,
                },
            });
            rows.push(row(
                purpose,
                detail,
                Some(panel.button(format!("daemon-watch-add-{key}"), "Watch", add)),
            ));
        }
    }
    Group::rows("Watches and reminders", rows)
}

fn confirm(
    panel: &Panel<'_>,
    key: &str,
    label: &str,
    command: Manage,
) -> aqua_ui::element::Element {
    if panel.form.confirmation.as_ref() == Some(&command) {
        ui::actions()
            .child(panel.button(format!("{key}-cancel"), "Cancel", Action::Dismiss))
            .child(panel.button(format!("{key}-confirm"), "Confirm", Action::Manage(command)))
            .build()
    } else {
        panel.button(key, label, Action::Confirm(command))
    }
}

fn workspace_rows(panel: &Panel<'_>) -> Group {
    use workspace::{Request, Response};
    let project = panel.form.project();
    let name = project_name(panel.host, &project);
    let command = |request| Manage::Workspace {
        project: project.clone(),
        request,
    };
    let show_list = Action::Manage(command(Request::List));
    let mut rows = vec![row(
        format!("{name} · Local notes"),
        "Notes stay on this computer, outside your repository.",
        Some(panel.button("daemon-notes", "Browse", show_list)),
    )];
    match &panel.form.workspace {
        None => {}
        Some(Response::Contents { folder, notes }) => {
            rows.push(row(
                format!("{} notes", notes.len()),
                folder.display().to_string(),
                None,
            ));
            for note in notes {
                let show = Action::Manage(command(Request::Read { name: note.clone() }));
                rows.push(row(
                    note.as_str(),
                    "",
                    Some(panel.button(format!("daemon-note-{}", note.as_str()), "Read", show)),
                ));
            }
            if !notes.is_empty() {
                rows.push(row(
                    "Delete all notes",
                    "Permanently remove the notes in this folder.",
                    Some(confirm(
                        panel,
                        "daemon-clear-notes",
                        "Delete all",
                        command(Request::Clear),
                    )),
                ));
            }
        }
        Some(Response::Note { name, text, .. }) => {
            rows.push(row(
                name.as_str(),
                text,
                Some(confirm(
                    panel,
                    "daemon-delete-note",
                    "Delete",
                    command(Request::Delete { name: name.clone() }),
                )),
            ));
        }
    }
    let erase = Manage::ClearCheckpoint { project };
    rows.push(row("Conversation checkpoint","Clear the saved summary used when a session restarts. Messages, memories and notes are kept.",Some(confirm(panel,"daemon-clear-checkpoint","Clear",erase))));
    Group::rows("Workspace", rows)
}

fn details(detail: &Detail) -> String {
    use artisan_api::RunOutcome;
    match detail {
        Detail::Note(text) => text.clone(),
        Detail::Run {
            engine,
            model,
            outcome,
            usage,
        } => {
            let outcome = match outcome {
                RunOutcome::Done => "Finished",
                RunOutcome::Failed => "Failed",
                RunOutcome::Refused => "Declined",
                RunOutcome::Interrupted => "Interrupted",
                RunOutcome::Cancelled => "Stopped",
            };
            let mut parts = vec![outcome.to_owned(), engine.display_name().to_owned()];
            parts.extend(model.iter().cloned());
            if *usage != Tokens::default() {
                parts.push(format!(
                    "{} input · {} cached · {} output",
                    usage.input, usage.cached, usage.output
                ));
            }
            parts.join(" · ")
        }
    }
}

fn history(panel: &Panel<'_>, core: &Core) -> Group {
    let host = panel.host;
    let scope = panel.form.scope.as_ref();
    let mut rows = host
        .settings
        .daemon_board()
        .activity
        .iter()
        .filter(|entry| scope.is_none_or(|id| id == &entry.project))
        .take(30)
        .enumerate()
        .map(|(index, entry)| {
            let name = project_name(host, &entry.project);
            let time = date(entry.at);
            let thread = entry
                .thread
                .as_ref()
                .filter(|id| host.thread_unavailable(id).is_none());
            let title = thread
                .and_then(|id| host.threads.get(id))
                .filter(|thread| thread.is_drone())
                .and_then(|thread| thread.title.as_deref())
                .unwrap_or_else(|| entry.role.label());
            let inspect =
                thread.map(|thread| inspect(panel, format!("daemon-activity-{index}"), thread));
            row(
                format!("{name} · {title} · {time}"),
                details(&entry.detail),
                inspect,
            )
        })
        .collect::<Vec<Setting>>();
    if rows.is_empty() {
        rows.push(row("No recent activity", "", None));
    }
    let refresh = panel.button("daemon-refresh", "Refresh", Action::Manage(Manage::Refresh));
    let saved = host.settings.daemon_board().briefing.as_ref().map_or_else(
        || "Based on completed work.".to_owned(),
        |entry| {
            format!(
                "Last written {}",
                date(entry.written.min(core.clock().timestamp()))
            )
        },
    );
    rows.push(row("Home", saved, Some(refresh)));
    Group::rows("Recent activity", rows)
}

pub(in crate::settings) fn activity(
    controller: &SettingsController,
    host: &HostData,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Emit,
) -> Vec<Group> {
    let panel = Panel {
        form: &controller.daemon,
        host,
        theme,
        emit,
    };
    let mut sections = panel.errors();
    sections.extend(work(&panel));
    sections.extend([
        watches(&panel),
        workspace_rows(&panel),
        history(&panel, core),
    ]);
    sections
}
