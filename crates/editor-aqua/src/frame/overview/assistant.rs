use super::{SURFACE, fact, frame, goal_row, shrinking};
use crate::core::{Core, Screen, SettingsPage};
use crate::frame::sidebar::{Command, Event};
use crate::inspector::Inspector;
use crate::sidebar::list::{RowState, row_state};
use crate::sidebar::view::ViewAction;
use crate::ui::kit::{Divider, HitArea, IconSize, Row, RowItem, Space, Spaced, TextRole};
use crate::ui::theme::ArtisanTheme;
use aqua_core::Role;
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use artisan_api::{
    ProjectId, StepStatus, TextContent,
    daemon::{Avatar, DAY},
};
use editor_assets::AssetId;
use std::rc::Rc;

pub(crate) fn assistant(
    theme: &ArtisanTheme,
    core: &Core,
    (inspector, conversation): (&Inspector, &crate::conversation::controller::Conversation),
    send: &Rc<dyn Fn(ViewAction)>,
    navigate: &Rc<dyn Fn(Event)>,
    height: f32,
    grooving: bool,
) -> Option<Element> {
    let Screen::Thread { host, thread } = core.workspace_screen() else {
        return None;
    };
    let owner = core.host(host)?;
    let chat = owner.threads.get(thread)?;
    let personal = chat.project_id.is_scratch();
    let profile = owner.settings.daemon_profile();
    let mut work = Vec::new();
    for (_, machine) in core
        .hosts()
        .filter(|(_, machine)| machine.switch(crate::core::HostSwitch::Daemon))
    {
        for task in machine.threads.values().filter(|t| {
            !t.archived
                && (t.is_daemon() || t.is_drone())
                && (personal || (machine.id == owner.id && t.project_id == chat.project_id))
        }) {
            let state = row_state(machine, task);
            if matches!(state, RowState::Waiting | RowState::Working) {
                work.push((state, machine, task));
            }
        }
    }
    work.sort_by_key(|(state, _, task)| {
        (
            *state != RowState::Waiting,
            std::cmp::Reverse(task.activity_at),
        )
    });
    let status = match work.first() {
        Some((RowState::Waiting, _, _)) => "Needs your input",
        Some(_) => "Working",
        None if profile.paused => "Paused",
        None if row_state(owner, chat) == RowState::Failed => "Last task failed",
        None if grooving => "Listening to music",
        None => "Available",
    };
    let mut rows = Container::column()
        .child(identity(theme, profile, status, send))
        .child(Divider::Rule.build(theme, SURFACE.padding_px()));
    if !personal && let Some(project) = owner.projects.get(&chat.project_id) {
        let mark = crate::ui::project_mark::Mark::of(owner, &chat.project_id, theme.colors.mode);
        rows = rows.child(
            RowItem::new(
                "daemon-card-project",
                *theme,
                Row::Key,
                SURFACE,
                project.name.clone(),
            )
            .leading(mark.view(theme.colors.text))
            .build(),
        );
    }
    for (state, machine, task) in work {
        rows = rows.child(task_row(theme, machine, task, state, send));
    }
    let id = thread.clone();
    let activity = Rc::clone(navigate);
    rows = rows.child(activity_row(
        theme,
        activity_label(owner, chat),
        move || activity(Event::Navigate(Command::Open(id.clone()))),
    ));
    if profile.background_limit > 0 {
        rows = rows.child(budget(theme, owner, core.clock().timestamp(), navigate));
    }
    let mut cards = Container::column()
        .spaced(Space::S8)
        .child(SURFACE.build(theme, vec![rows.build()]));
    if inspector
        .open()
        .is_some_and(|(machine, id)| machine == host && id == thread)
        && let Some(details) = details(theme, inspector)
    {
        cards = cards.child(details);
    }
    if conversation.host_is_current(core)
        && conversation
            .open
            .as_ref()
            .is_some_and(|(machine, id)| machine == host && id == thread)
    {
        let links = super::links::Links::latest(conversation);
        let mut actions = Vec::new();
        if let Some(url) = links.pull {
            actions.push(result_link(
                theme,
                navigate,
                "Pull request",
                AssetId::TABLER_GIT_BRANCH,
                &url,
            ));
        }
        if let Some(url) = links.preview {
            actions.push(result_link(
                theme,
                navigate,
                "Preview",
                AssetId::TABLER_WORLD,
                &url,
            ));
        }
        if !actions.is_empty() {
            cards = cards.child(SURFACE.build(theme, actions));
        }
    }
    let list = Scroll::new()
        .layout("column")
        .style(shrinking().max_height(Length::Px(height)))
        .child(cards.build())
        .build()
        .with_key("daemon-card-scroll");
    Some(frame(list, AlignItems::START, "artisan-daemon-card"))
}

fn result_link(
    theme: &ArtisanTheme,
    navigate: &Rc<dyn Fn(Event)>,
    title: &'static str,
    icon: AssetId,
    url: &url::Url,
) -> Element {
    let emit = Rc::clone(navigate);
    let destination = url.to_string();
    let label = if url.host_str() == Some("github.com") {
        format!(
            "{title} #{}",
            url.path()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .expect("invariant: a pull request has a number")
        )
    } else {
        format!("{title} on {}", url.origin().ascii_serialization())
    };
    let palette = *theme;
    let hint = destination.clone();
    RowItem::new(
        format!("daemon-result-{title}"),
        *theme,
        Row::ListItem(crate::ui::kit::Density::Regular),
        SURFACE,
        label,
    )
    .leading(IconSize::Md.glyph(icon, theme.colors.text_muted.to_reference_paint()))
    .trailing(IconSize::Sm.glyph(
        AssetId::TABLER_CHEVRON_RIGHT,
        theme.colors.text_muted.to_reference_paint(),
    ))
    .hint(move || super::hint_card(&palette, title, &[super::Phrase::Muted(hint.clone())]))
    .on_activate(move || emit(Event::Navigate(Command::OpenUrl(destination.clone()))))
    .build()
}

fn identity(
    theme: &ArtisanTheme,
    profile: &artisan_api::daemon::Profile,
    status: &str,
    send: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let mark = crate::ui::project_mark::Mark::default();
    let portrait = match profile.avatar {
        Avatar::Studio => editor_ui::companion::view(profile.appearance, 144.),
        icon => crate::frame::inbox::avatar(
            theme,
            &ProjectId::scratch(),
            &mark,
            (icon, profile.appearance),
            IconSize::Xl,
        ),
    };
    let settings = Rc::clone(send);
    let name = Container::row()
        .spaced(Space::S6)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .max_width(Length::Pct(100.)),
        )
        .child(
            TextRole::Heading
                .text(theme, profile.name.clone())
                .wrap(false)
                .overflow(OverflowMode::EndEllipsis)
                .style(shrinking().min_width(Length::Px(0.)))
                .build(),
        )
        .child(IconSize::Sm.glyph(
            AssetId::TABLER_CHEVRON_RIGHT,
            theme.colors.text_muted.to_reference_paint(),
        ))
        .build();
    HitArea::new(
        "daemon-profile",
        theme,
        Role::Button,
        format!("Customize {}", profile.name),
    )
    .child(
        Container::column()
            .width(Length::Pct(100.))
            .padded(Space::S12)
            .spaced(Space::S4)
            .style(Style::new().align(AlignItems::CENTER))
            .child(portrait)
            .child(name)
            .child(
                TextRole::Label
                    .text(theme, status.to_owned())
                    .hsl_color(theme.colors.text_muted.to_reference_text_color())
                    .build(),
            )
            .build(),
    )
    .on_activate(move || settings(ViewAction::Navigate(Screen::Settings(SettingsPage::Daemon))))
    .build()
}

fn task_row(
    theme: &ArtisanTheme,
    machine: &crate::core::HostData,
    task: &artisan_api::Thread,
    state: RowState,
    send: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let profile = machine.settings.daemon_profile();
    let action = ViewAction::OpenThread {
        host: machine.id.clone(),
        instance: machine.instance(),
        thread: task.id.clone(),
    };
    let emit = Rc::clone(send);
    let project = machine.projects.get(&task.project_id);
    let label = task
        .title
        .as_deref()
        .filter(|_| task.is_drone())
        .or_else(|| {
            project
                .map(|p| p.name.as_str())
                .filter(|_| !task.project_id.is_scratch())
        })
        .unwrap_or("Personal chat");
    let mark = crate::ui::project_mark::Mark::of(machine, &task.project_id, theme.colors.mode);
    let icon = crate::frame::inbox::avatar(
        theme,
        &task.project_id,
        &mark,
        (profile.avatar, profile.appearance),
        IconSize::Md,
    );
    let detail = if state == RowState::Waiting {
        "Review"
    } else {
        "Working"
    };
    RowItem::new(
        format!("daemon-task-{}-{}", machine.id, task.id),
        *theme,
        Row::ListItem(crate::ui::kit::Density::Regular),
        SURFACE,
        label.to_owned(),
    )
    .leading(icon)
    .trailing(
        TextRole::Caption
            .text(theme, detail.to_owned())
            .hsl_color(theme.colors.text_muted.to_reference_text_color())
            .build(),
    )
    .on_activate(move || emit(action.clone()))
    .build()
}

fn details(theme: &ArtisanTheme, inspector: &Inspector) -> Option<Element> {
    let mut rows = Vec::new();
    let summary = inspector.summary();
    if let Some(goal) = &summary.goal {
        rows.push(goal_row(theme, goal));
    }
    if let Some(steps) = summary.plan.inline().filter(|s| !s.is_empty()) {
        let done = steps
            .iter()
            .filter(|s| s.status == StepStatus::Done)
            .count();
        let current = steps
            .iter()
            .find_map(|s| match &s.text {
                TextContent::Inline(text) if s.status == StepStatus::InProgress => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .unwrap_or("Plan");
        rows.push(fact(
            theme,
            AssetId::TABLER_CHECK,
            current,
            &format!("{done}/{}", steps.len()),
        ));
    }
    if let Some(edits) = &summary.edits {
        rows.push(fact(
            theme,
            AssetId::TABLER_FILE_DIFF,
            "Changes",
            &format!("+{}  −{}", edits.added, edits.removed),
        ));
    }
    (!rows.is_empty()).then(|| SURFACE.build(theme, rows))
}

fn activity_label(host: &crate::core::HostData, chat: &artisan_api::Thread) -> String {
    let name = if chat.project_id.is_scratch() {
        host.settings.daemon_profile().name.as_str()
    } else {
        host.projects
            .get(&chat.project_id)
            .map_or("Project", |p| p.name.as_str())
    };
    format!("Activity for {name}")
}

pub(crate) fn compact_activity(
    theme: &ArtisanTheme,
    core: &Core,
    navigate: Rc<dyn Fn(Event)>,
) -> Option<Element> {
    let Screen::Thread { host, thread } = core.workspace_screen() else {
        return None;
    };
    let owner = core.host(host)?;
    let chat = owner.threads.get(thread).filter(|chat| chat.is_daemon())?;
    let id = thread.clone();
    let edge = super::super::strip::height(theme);
    let icon = Container::row()
        .height(edge)
        .width(edge)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(aqua_ui::JustifyContent::CENTER),
        )
        .child(IconSize::Md.glyph(
            AssetId::TABLER_LIST_DETAILS,
            theme.colors.text_muted.to_reference_paint(),
        ))
        .build();
    Some(
        HitArea::new(
            "daemon-compact-activity",
            theme,
            Role::Button,
            activity_label(owner, chat),
        )
        .child(icon)
        .on_activate(move || navigate(Event::Navigate(Command::Open(id.clone()))))
        .build_inline(),
    )
}

fn activity_row(theme: &ArtisanTheme, label: String, activate: impl Fn() + 'static) -> Element {
    RowItem::new(
        "daemon-activity-card",
        *theme,
        Row::ListItem(crate::ui::kit::Density::Regular),
        SURFACE,
        "Activity",
    )
    .leading(IconSize::Md.glyph(
        AssetId::TABLER_LIST_DETAILS,
        theme.colors.text_muted.to_reference_paint(),
    ))
    .trailing(IconSize::Sm.glyph(
        AssetId::TABLER_CHEVRON_RIGHT,
        theme.colors.text_muted.to_reference_paint(),
    ))
    .on_activate(activate)
    .build()
    .aria_label(label)
}

fn budget(
    theme: &ArtisanTheme,
    owner: &crate::core::HostData,
    now: artisan_api::Timestamp,
    navigate: &Rc<dyn Fn(Event)>,
) -> Element {
    let ledger = &owner.settings.daemon_board().ledger;
    let used = if ledger.day == now.div_euclid(DAY) {
        ledger.background
    } else {
        0
    };
    let limit = owner.settings.daemon_profile().background_limit;
    let percent = (100. * f64::from(used) / f64::from(limit)).min(100.);
    let hint = format!("{used} of {limit} background requests used today.");
    let palette = *theme;
    let usage = Rc::clone(navigate);
    RowItem::new(
        "daemon-budget",
        *theme,
        Row::ListItem(crate::ui::kit::Density::Regular),
        SURFACE,
        hint.clone(),
    )
    .leading(IconSize::Md.glyph(
        AssetId::TABLER_ARROWS_HORIZONTAL,
        theme.colors.text_muted.to_reference_paint(),
    ))
    .trailing(
        TextRole::Caption
            .text(theme, format!("{used}/{limit}"))
            .hsl_color(theme.colors.text_muted.to_reference_text_color())
            .build(),
    )
    .body(crate::ui::progress::bar(
        theme,
        percent,
        crate::ui::progress::HEIGHT,
    ))
    .hint(move || {
        super::hint_card(
            &palette,
            "Background usage",
            &[super::Phrase::Muted(hint.clone())],
        )
    })
    .on_activate(move || usage(Event::Navigate(Command::Usage)))
    .build()
}
