use super::controls::{Group, Panel, Setting, row};
use super::{
    Action, Assignment, Change, Choice, Emit, Field, HostData, OptionValue, Role,
    SettingsController,
};
use crate::settings::ui;
use artisan_api::daemon::{Catalog, DAY};
use artisan_api::{EngineId, Model, Seat, Timestamp};
use editor_ui::{local_time, select::SelectEntry, theme::ArtisanTheme};

fn change(value: Change) -> Action {
    Action::Select(OptionValue::Change(value))
}

fn role_hint(role: Role) -> &'static str {
    match role {
        Role::Personal => "Answers you and coordinates work across projects.",
        Role::Project => "Keeps the conversation and context for each project.",
        Role::Drone => "Carries out tasks and verifies the results.",
        Role::Stimuli => "Checks whether a development event needs attention.",
        Role::Summary => "Writes the saved briefing on Home.",
        Role::Memory => "Condenses longer chats into local checkpoints.",
    }
}

fn model<'a>(host: &'a HostData, choice: &Choice) -> Option<&'a Model> {
    host.engines
        .get(&choice.engine)?
        .models
        .iter()
        .find(|model| model.id == choice.model)
}

fn label(host: &HostData, choice: &Choice) -> String {
    let name = model(host, choice).map_or(choice.model.as_str(), |model| model.name.as_str());
    format!("{} · {name}", choice.engine.display_name())
}

fn catalog(host: &HostData, role: Role, now: Timestamp) -> Catalog<'_> {
    let profile = host.settings.daemon_profile();
    let board = host.settings.daemon_board();
    let engines = EngineId::ALL
        .into_iter()
        .filter_map(|id| host.engines.get(&id))
        .filter(|status| {
            let key = status.engine.enabled_setting();
            artisan_api::switch_decl(key).switch(host.setting(key)).on()
        })
        .collect();
    Catalog {
        engines,
        resting: &board.resting,
        cooling: &board.cooling,
        now,
        reserve: if role.maintenance() || role == Role::Drone {
            profile.reserve
        } else {
            0
        },
        images: false,
        metered: profile.metered_limit > 0
            && (board.ledger.day != now.div_euclid(DAY)
                || board.ledger.metered < u32::from(profile.metered_limit)),
    }
}

fn available(host: &HostData, catalog: &Catalog<'_>, choice: &Choice) -> String {
    let selected = match catalog.select(choice) {
        Ok(selected) => selected,
        Err(error) => return error.to_string(),
    };
    let status = host
        .engines
        .get(&choice.engine)
        .expect("invariant: a selected model is in the host catalog");
    let usage = match &selected.seat {
        Seat::Primary => status.usage.as_ref(),
        Seat::Pooled { account } => status
            .accounts
            .iter()
            .find(|other| other.id == *account)
            .and_then(|other| other.usage.as_ref()),
    };
    let source = if selected.metered {
        "Metered"
    } else if choice.engine == EngineId::OpenCode {
        "OpenCode"
    } else {
        "Subscription"
    };
    let Some(window) = usage.and_then(|usage| {
        usage
            .windows
            .iter()
            .filter(|window| window.resets_at.is_none_or(|reset| reset > catalog.now))
            .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
    }) else {
        return format!("{source} · Usage unavailable");
    };
    let remaining = (100.0 - window.used_percent).clamp(0.0, 100.0);
    let reset = window
        .resets_at
        .and_then(local_time::date_and_time)
        .map_or_else(String::new, |date| format!(" · Resets {date}"));
    format!("{source} · {remaining:.0}% left{reset}")
}

fn reasoning(panel: &Panel<'_>, index: Option<usize>, choice: &Choice) -> Option<Setting> {
    let model = model(panel.host, choice)?;
    let options = if choice.engine == EngineId::OpenCode {
        model
            .variants
            .iter()
            .map(|variant| (&variant.id, &variant.label))
            .collect::<Vec<_>>()
    } else {
        model
            .efforts
            .iter()
            .map(|effort| (effort, effort))
            .collect()
    };
    if options.is_empty() {
        return None;
    }
    let value = |reasoning| OptionValue::Change(Change::Reasoning(index, reasoning));
    let mut entries = vec![SelectEntry::item(value(None), "Default")];
    entries.extend(
        options
            .into_iter()
            .map(|(id, name)| SelectEntry::item(value(Some(id.clone())), name.clone())),
    );
    let key = index.map_or("daemon-effort", |i| {
        [
            "daemon-effort-1",
            "daemon-effort-2",
            "daemon-effort-3",
            "daemon-effort-4",
        ][i]
    });
    let control = panel.select(
        key,
        "Default",
        Some(value(choice.reasoning.clone())),
        entries,
    );
    Some(row("Reasoning", "", Some(control)))
}

fn model_entries(
    host: &HostData,
    catalog: &Catalog<'_>,
    assignment: &Assignment,
) -> (Vec<SelectEntry<OptionValue>>, Vec<SelectEntry<OptionValue>>) {
    let preferred = |choice| OptionValue::Change(Change::Preferred(choice));
    let mut choices = vec![SelectEntry::item(preferred(None), "Default model")];
    let mut additions = Vec::new();
    for engine in &catalog.engines {
        for model in engine.models.iter() {
            let choice = Choice::of(engine.engine, model);
            let title = label(host, &choice);
            let selected = assignment
                .preferred
                .as_ref()
                .filter(|picked| picked.same_model(&choice))
                .unwrap_or(&choice);
            choices.push(SelectEntry::item(
                preferred(Some(selected.clone())),
                title.clone(),
            ));
            if !assignment
                .preferred
                .iter()
                .chain(&assignment.fallbacks)
                .any(|picked| picked.same_model(&choice))
            {
                additions.push(SelectEntry::item(
                    OptionValue::Change(Change::Add(choice)),
                    title,
                ));
            }
        }
    }
    (choices, additions)
}

fn choice_rows(panel: &Panel<'_>, catalog: &Catalog<'_>, assignment: &Assignment) -> Vec<Setting> {
    let host = panel.host;
    let preferred = |choice| OptionValue::Change(Change::Preferred(choice));
    let mut chosen = assignment.clone();
    chosen.preferred = catalog.primary(assignment, host.settings.default_engine_config());
    let (choices, additions) = model_entries(host, catalog, &chosen);
    let model = panel.select(
        "daemon-model",
        "Select model",
        Some(preferred(assignment.preferred.clone())),
        choices,
    );
    let active = chosen.preferred.as_ref();
    let detail = active.map_or_else(
        || "No model available. Check sign-in, limits and enabled engines.".to_owned(),
        |choice| {
            format!(
                "{} · {}",
                label(host, choice),
                available(host, catalog, choice)
            )
        },
    );
    let mut rows = vec![row("Preferred model", detail, Some(model))];
    if let Some(choice) = &assignment.preferred {
        rows.extend(reasoning(panel, None, choice));
    }
    for (index, choice) in assignment.fallbacks.iter().enumerate() {
        let buttons = ui::actions()
            .children((index > 0).then(|| {
                panel.button(
                    format!("daemon-earlier-{index}"),
                    "Move up",
                    change(Change::Promote(index)),
                )
            }))
            .child(panel.button(
                format!("daemon-remove-{index}"),
                "Remove",
                change(Change::Remove(index)),
            ))
            .build();
        rows.push(row(
            format!("{}. {}", index + 1, label(host, choice)),
            available(host, catalog, choice),
            Some(buttons),
        ));
        rows.extend(reasoning(panel, Some(index), choice));
    }
    if assignment.fallbacks.len() < 4 && !additions.is_empty() {
        let control = panel.select("daemon-fallback", "Add model", None, additions);
        rows.push(row(
            "Fallbacks",
            "Tried in order before a task starts. Only models you add can take over.",
            Some(control),
        ));
        if let Some(suggestion) = catalog.suggestions(&chosen).into_iter().next() {
            let why = if chosen
                .preferred
                .as_ref()
                .is_some_and(|primary| primary.engine == suggestion.engine)
            {
                "May share the same allowance"
            } else {
                "Different engine"
            };
            let title = format!("Suggested · {}", label(host, &suggestion));
            let detail = format!("{why} · {}", available(host, catalog, &suggestion));
            rows.push(row(
                title,
                detail,
                Some(panel.button("daemon-suggested", "Add", change(Change::Add(suggestion)))),
            ));
        }
    }
    rows
}

fn usage(panel: &Panel<'_>, now: Timestamp) -> Group {
    let board = panel.host.settings.daemon_board();
    let profile = panel.host.settings.daemon_profile();
    let current = board.ledger.day == now.div_euclid(DAY);
    let background = if current { board.ledger.background } else { 0 };
    let metered = if current { board.ledger.metered } else { 0 };
    Group::rows(
        "Usage on this computer",
        vec![
            panel.edit(
                Field::Reserve,
                "Conversation reserve",
                "Percent of reported allowance protected from background work.",
                &profile.reserve.to_string(),
            ),
            panel.edit(
                Field::Background,
                "Background requests per day",
                &format!("{background} used today. Includes workers, checks, memory and Home."),
                &profile.background_limit.to_string(),
            ),
            panel.edit(
                Field::Metered,
                "Metered requests per day",
                &format!(
                    "{metered} used today. Zero blocks paid API routes. Costs vary by request."
                ),
                &profile.metered_limit.to_string(),
            ),
        ],
    )
}

pub(in crate::settings) fn models(
    controller: &SettingsController,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Emit,
) -> Vec<Group> {
    let panel = Panel {
        form: &controller.daemon,
        host,
        theme,
        emit,
    };
    let mut groups = panel.errors();
    let id = panel.form.project();
    let role = panel.form.role();
    let now = artisan_api::now();
    let profile = host.settings.daemon_profile();
    let assignment = profile.assignment(&id, role);
    let entries = Role::ALL
        .into_iter()
        .filter(|role| id.is_scratch() || !matches!(role, Role::Personal | Role::Summary))
        .map(|role| SelectEntry::item(OptionValue::Role(role), role.label()))
        .collect();
    let select = panel.select(
        "daemon-role",
        "Role",
        Some(OptionValue::Role(role)),
        entries,
    );
    let mut which = vec![
        panel.scope("daemon-model-scope"),
        row("Role", role_hint(role), Some(select)),
    ];
    let configured = if id.is_scratch() {
        profile.roles.contains_key(&role)
    } else {
        profile
            .projects
            .get(&id)
            .is_some_and(|rules| rules.roles.contains_key(&role))
    };
    if configured {
        which.push(row(
            "Reset role",
            if id.is_scratch() {
                "Use the default model and instructions."
            } else {
                "Use the shared model and instructions."
            },
            Some(panel.button("daemon-default-role", "Reset", change(Change::InheritRole))),
        ));
    }
    groups.push(Group::rows("Model routing", which));
    let mut rows = choice_rows(&panel, &catalog(host, role, now), &assignment);
    let ledger = &host.settings.daemon_board().ledger;
    let total = if ledger.day == now.div_euclid(DAY) {
        ledger.totals(panel.form.scope.as_ref(), role)
    } else {
        artisan_api::daemon::board::RoleUsage::default()
    };
    let used = total.requests;
    let detail = if panel.form.scope.is_some() {
        profile
            .roles
            .get(&role)
            .and_then(|global| global.daily_limit)
            .map_or_else(
                || format!("{used} here today. Leave blank for no project limit."),
                |limit| format!("{used} here today. The shared limit of {limit} still applies."),
            )
    } else {
        format!("{used} requests today across all projects. Leave blank for no extra limit.")
    };
    let limit = if configured {
        assignment.daily_limit
    } else {
        None
    };
    rows.push(panel.edit(
        Field::Limit,
        "Daily role limit",
        &detail,
        &limit.map_or_else(String::new, |n| n.to_string()),
    ));
    let tokens = total.tokens;
    if tokens != artisan_api::daemon::board::Tokens::default() {
        let input = editor_ui::locale::integer(tokens.input);
        let cached = editor_ui::locale::integer(tokens.cached);
        let output = editor_ui::locale::integer(tokens.output);
        rows.push(row(
            "Reported tokens today",
            format!("{input} input · {cached} cached · {output} output"),
            None,
        ));
    }
    rows.push(panel.edit(
        Field::Instructions,
        "Role instructions",
        "Extra guidance for this role.",
        &assignment.instructions,
    ));
    groups.push(Group::rows(role.label(), rows));
    if id.is_scratch() {
        groups.push(usage(&panel, now));
    }
    groups
}
