use super::controls::{Group, Panel, Setting, row};
use super::{Action, Emit, HostData, Manage, SettingsController, project_name, workspace};
use crate::settings::ui;
use artisan_api::daemon::{
    Role,
    board::{Condition, Detail, Tokens},
    control::WatchRequest,
};
use artisan_api::{ProjectId, ThreadId, Timestamp};
use editor_core::Core;
use editor_ui::{local_time, theme::ArtisanTheme};

fn date(at: Timestamp) -> String {
    local_time::date_and_time(at).unwrap_or_else(|| "Time unavailable".to_owned())
}

fn included(panel: &Panel<'_>, host: &HostData, project: &ProjectId) -> bool {
    panel
        .form
        .scope
        .as_ref()
        .is_none_or(|id| host.id == panel.host.id && id == project)
        && (project.is_scratch()
            || host
                .projects
                .get(project)
                .is_some_and(|project| !project.removed))
}

fn inspect(
    panel: &Panel<'_>,
    host: &HostData,
    key: String,
    id: &ThreadId,
) -> aqua_ui::element::Element {
    panel.button(key, "Open", Action::Inspect(host.id.clone(), id.clone()))
}

fn work(panel: &Panel<'_>, core: &Core) -> Group {
    let mut threads = core
        .hosts()
        .flat_map(|(_, host)| {
            host.threads
                .values()
                .filter(move |thread| {
                    (host.is_waiting(&thread.id) || host.is_working(&thread.id))
                        && included(panel, host, &thread.project_id)
                })
                .map(move |thread| (host, thread))
        })
        .collect::<Vec<_>>();
    threads.sort_by_key(|(host, thread)| {
        (
            !host.is_waiting(&thread.id),
            std::cmp::Reverse(thread.updated_at),
            &host.id,
            &thread.id,
        )
    });
    let mut rows = vec![panel.scope("daemon-activity-scope")];
    if threads.is_empty() {
        rows.push(row("No active tasks", "", None));
    }
    for (host, thread) in threads {
        let state = if !host.is_live() {
            "Offline"
        } else if host.is_waiting(&thread.id) {
            "Needs you"
        } else {
            "Working"
        };
        let name = project_name(host, &thread.project_id);
        let task = thread.title.as_deref().unwrap_or("Conversation");
        let mut detail = vec![task, host.name.as_str()];
        if let Some(branch) = host
            .repository(&thread.project_id)
            .and_then(|repo| repo.branch.as_deref())
        {
            detail.push(branch);
        }
        rows.push(row(
            format!("{name} · {state}"),
            detail.join(" · "),
            Some(inspect(
                panel,
                host,
                format!("daemon-active-{}-{}", host.id, thread.id),
                &thread.id,
            )),
        ));
    }
    Group::rows("Running now", rows)
}

fn watches(panel: &Panel<'_>, core: &Core) -> Group {
    let mut rows = Vec::new();
    let project = panel.form.project();
    for (_, host) in core.hosts() {
        for (id, watch) in &host.settings.daemon_board().watches {
            if !included(panel, host, &watch.project) {
                continue;
            }
            let label = match watch.condition {
                Condition::Reminder { at } => format!("Reminder · {}", date(at)),
                Condition::Tests => "Tests".into(),
                Condition::Checks => "Checks".into(),
                Condition::Reviews => "Reviews".into(),
            };
            let name = project_name(host, &watch.project);
            let location = if host.is_live() {
                host.name.clone()
            } else {
                format!("{} · Offline", host.name)
            };
            let remove = host.is_live().then(|| {
                panel.button(
                    format!("daemon-watch-{}-{id}", host.id),
                    "Remove",
                    Action::RemoveWatch {
                        host: host.id.clone(),
                        instance: host.instance(),
                        project: watch.project.clone(),
                        id: id.clone(),
                    },
                )
            });
            rows.push(row(
                format!("{name} · {label} · {location}"),
                &watch.purpose,
                remove,
            ));
        }
    }
    let watches = &panel.host.settings.daemon_board().watches;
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
    let mut activity = core
        .hosts()
        .flat_map(|(_, host)| {
            host.settings
                .daemon_board()
                .activity
                .iter()
                .filter(move |entry| included(panel, host, &entry.project))
                .map(move |entry| (host, entry))
        })
        .collect::<Vec<_>>();
    activity.sort_by_key(|(_, entry)| std::cmp::Reverse(entry.at));
    let total = activity.len();
    let expanded = panel.form.expanded_history;
    let mut rows = activity
        .into_iter()
        .take(if expanded { total } else { 3 })
        .enumerate()
        .map(|(index, (host, entry))| {
            let name = project_name(host, &entry.project);
            let time = date(entry.at);
            let thread = entry
                .thread
                .as_ref()
                .filter(|id| host.thread_unavailable(id).is_none());
            let label = match entry.role {
                Role::Personal | Role::Project => {
                    format!("{name} · {time}")
                }
                role @ (Role::Drone | Role::Stimuli | Role::Memory | Role::Summary) => {
                    let task = thread
                        .and_then(|id| host.threads.get(id))
                        .filter(|thread| thread.is_drone())
                        .and_then(|thread| thread.title.as_deref())
                        .unwrap_or_else(|| role.label());
                    format!("{name} · {task} · {time}")
                }
            };
            let inspect = thread.map(|thread| {
                inspect(
                    panel,
                    host,
                    format!("daemon-activity-{}-{thread}-{index}", host.id),
                    thread,
                )
            });
            row(
                label,
                format!("{} · {}", details(&entry.detail), host.name),
                inspect,
            )
        })
        .collect::<Vec<Setting>>();
    if total > 3 {
        let button = if expanded { "Show fewer" } else { "Show all" };
        rows.push(row(
            format!("Showing {} of {total} updates", rows.len()),
            "",
            Some(panel.button(
                "daemon-more-activity",
                button,
                Action::ExpandHistory(!expanded),
            )),
        ));
    }
    let refresh = panel.button("daemon-refresh", "Refresh", Action::Manage(Manage::Refresh));
    let saved = panel
        .host
        .settings
        .daemon_board()
        .briefing
        .as_ref()
        .map_or_else(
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
    sections.extend([
        work(&panel, core),
        history(&panel, core),
        watches(&panel, core),
        workspace_rows(&panel),
    ]);
    sections
}
