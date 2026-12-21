use crate::core::{Core, HostData, HostId, HostInstance, Screen, SettingsPage};
use crate::settings::ui;
use crate::sidebar::view::ViewAction;
use crate::ui::{
    kit::{ButtonTone, Space, Spaced, TextRole},
    local_time,
    project_mark::Mark,
    theme::ArtisanTheme,
};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use artisan_api::{ProjectId, ThreadId, Timestamp, daemon::board::Entry};
use std::{cell::RefCell, rc::Rc};

type Emit = Rc<dyn Fn(ViewAction)>;

#[derive(Debug, Clone)]
pub(super) struct Quote {
    host: HostId,
    instance: HostInstance,
    thread: ThreadId,
    pub(super) text: String,
}

impl Quote {
    pub(super) fn current(&self, core: &Core) -> bool {
        core.daemon_enabled()
            && core.host_if_instance(&self.host, self.instance).is_some()
            && matches!(core.workspace_screen(), Screen::Thread { host, thread } if *host==self.host && *thread==self.thread)
    }

    pub(super) fn matches(&self, target: &crate::composer::controller::ComposerTarget) -> bool {
        matches!(target, crate::composer::controller::ComposerTarget::Thread { host, thread } if *host==self.host && *thread==self.thread)
    }
}

pub(super) type Draft = Rc<RefCell<Option<Quote>>>;

fn open(host: &HostData, thread: ThreadId) -> ViewAction {
    ViewAction::OpenThread {
        host: host.id.clone(),
        instance: host.instance(),
        thread,
    }
}

pub(super) fn label(host: &HostData, project: &ProjectId) -> String {
    if project.is_scratch() {
        return host.settings.daemon_profile().name.clone();
    }
    host.repository(project)
        .and_then(|repo| repo.web_url.as_deref())
        .map_or_else(
            || {
                host.projects
                    .get(project)
                    .map_or_else(|| "Project".to_owned(), |project| project.name.clone())
            },
            crate::sidebar::list::qualified_label,
        )
}

fn quote_action(
    target: &HostData,
    thread: ThreadId,
    text: String,
    emit: &Emit,
    quote: &Draft,
) -> impl Fn() + 'static {
    let send = Rc::clone(emit);
    let draft = Rc::clone(quote);
    let navigate = open(target, thread.clone());
    let topic = Quote {
        host: target.id.clone(),
        instance: target.instance(),
        thread,
        text,
    };
    move || {
        *draft.borrow_mut() = Some(topic.clone());
        send(navigate.clone());
    }
}

fn update(
    host: &HostData,
    entry: &Entry,
    theme: &ArtisanTheme,
    emit: &Emit,
    discuss: Element,
) -> Element {
    let id = entry.project.conversation();
    let unavailable = !host.can_open_conversation(&id);
    let navigate = open(host, id);
    let details = Rc::clone(emit);
    let key = format!("daemon-home-{}-{}", host.id, entry.project);
    let button = ui::button(
        theme,
        key,
        "Open",
        ButtonTone::Quiet,
        unavailable,
        move || details(navigate.clone()),
    );
    let title = label(host, &entry.project);
    let mark = Mark::of(host, &entry.project, theme.colors.mode);
    let date = local_time::date_and_time(entry.at).unwrap_or_else(|| "Earlier".to_owned());
    let caption = if host.is_live() {
        date
    } else {
        format!("Offline · {date}")
    };
    let name = Container::row()
        .spaced(Space::S8)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .flex_grow(1.0)
                .min_width(Length::Pct(0.0)),
        )
        .child(mark.view(theme.colors.text))
        .child(ui::label(theme, title))
        .build();
    let heading = Container::row()
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(name)
        .children((!theme.form.phone()).then(|| ui::desc(theme, caption.clone())))
        .child(discuss)
        .child(button)
        .build();
    ui::block(
        ui::stack(Space::S8)
            .child(heading)
            .children(theme.form.phone().then(|| ui::desc(theme, caption)))
            .child(
                TextRole::Label
                    .text(theme, entry.text.clone())
                    .selectable(true)
                    .build(),
            )
            .build(),
    )
}

fn pending(core: &Core, theme: &ArtisanTheme, emit: &Emit) -> Vec<Element> {
    let mut tasks = core
        .hosts()
        .flat_map(|(_, host)| {
            host.threads
                .values()
                .filter(move |thread| !thread.archived && host.is_waiting(&thread.id))
                .map(move |thread| (host, thread))
        })
        .collect::<Vec<_>>();
    tasks.sort_by_key(|(_, thread)| std::cmp::Reverse(thread.activity_at));
    tasks
        .into_iter()
        .map(|(host, thread)| review(host, thread, theme, emit))
        .collect()
}

pub(super) fn review(
    host: &HostData,
    thread: &artisan_api::Thread,
    theme: &ArtisanTheme,
    emit: &Emit,
) -> Element {
    let key = format!("daemon-review-{}-{}", host.id, thread.id);
    let navigate = open(host, thread.id.clone());
    let review = Rc::clone(emit);
    let title = label(host, &thread.project_id);
    let detail = thread
        .title
        .as_deref()
        .unwrap_or("A task is waiting for your answer.");
    ui::row(
        theme,
        title,
        detail,
        Some(ui::button(
            theme,
            key,
            "Review",
            ButtonTone::Neutral,
            false,
            move || review(navigate.clone()),
        )),
    )
}

pub(super) fn history(
    host: &HostData,
    thread: &artisan_api::Thread,
    theme: &ArtisanTheme,
    emit: &Emit,
    quote: &Draft,
    stop: impl Fn() + 'static,
) -> Element {
    let id = thread.project_id.conversation();
    let title = thread.title.as_deref().unwrap_or("Conversation");
    let topic = match &thread.spawned_by {
        Some(task) if thread.is_drone() => format!("{title} (task {task}, thread {})", thread.id),
        Some(_) | None => format!("{title} (thread {})", thread.id),
    };
    let ready = host.can_open_conversation(&id);
    let chat = ui::button(
        theme,
        "daemon-discuss",
        "Discuss in chat",
        ButtonTone::Primary,
        !ready,
        quote_action(host, id, topic, emit, quote),
    );
    let working = host.is_working(&thread.id);
    let buttons = ui::actions()
        .children(working.then(|| {
            ui::button(
                theme,
                "daemon-stop-task",
                "Stop",
                ButtonTone::Neutral,
                !host.is_live(),
                stop,
            )
        }))
        .child(chat)
        .build();
    let state = if working {
        "Working"
    } else if thread.is_drone() {
        "Task history"
    } else {
        "Conversation history"
    };
    ui::card(
        theme,
        vec![ui::row(
            theme,
            state,
            label(host, &thread.project_id),
            Some(buttons),
        )],
    )
}

fn briefing(
    core: &Core,
    target: &HostData,
    theme: &ArtisanTheme,
    emit: &Emit,
    quote: &Draft,
) -> Vec<Element> {
    let mut entries = core
        .hosts()
        .map(|(_, host)| host)
        .filter(|host| host.switch(crate::core::HostSwitch::Daemon))
        .flat_map(|host| {
            host.settings
                .daemon_board()
                .home()
                .into_iter()
                .filter(move |entry| {
                    host.projects
                        .get(&entry.project)
                        .is_some_and(|project| !project.removed)
                })
                .enumerate()
                .map(move |(rank, entry)| (host, entry, rank))
        })
        .collect::<Vec<_>>();
    entries.sort_by_key(|(_, entry, rank)| (*rank, std::cmp::Reverse(entry.at)));
    let personal = ProjectId::scratch().conversation();
    let disabled = !target.can_open_conversation(&personal);
    entries
        .into_iter()
        .take(5)
        .map(|(host, entry, _)| {
            let name = label(host, &entry.project);
            let text = format!(
                "{name} · {} ({}/{})",
                entry.text, entry.source.thread, entry.source.item
            );
            let discuss = ui::button(
                theme,
                format!("daemon-quote-{}-{}", host.id, entry.project),
                "Discuss",
                ButtonTone::Quiet,
                disabled,
                quote_action(target, personal.clone(), text, emit, quote),
            );
            update(host, entry, theme, emit, discuss)
        })
        .collect()
}

fn section(theme: &ArtisanTheme, title: &str, rows: Vec<Element>) -> Option<Element> {
    (!rows.is_empty()).then(|| {
        ui::stack(Space::S8)
            .child(TextRole::Title.text(theme, title).build())
            .child(ui::card(theme, rows))
            .build()
    })
}

fn actions(host: &HostData, theme: &ArtisanTheme, emit: &Emit) -> Element {
    let personal = ProjectId::scratch().conversation();
    let ready = host.can_open_conversation(&personal);
    let navigate = open(host, personal);
    let ask = format!("Message {}", host.settings.daemon_profile().name);
    let send = Rc::clone(emit);
    let plus = Rc::clone(emit);
    let activity = Rc::clone(emit);
    Container::row()
        .spaced(Space::S8)
        .style(Style::new().wrap(true))
        .child(ui::button(
            theme,
            "daemon-message",
            ask,
            ButtonTone::Primary,
            !ready,
            move || send(navigate.clone()),
        ))
        .child(ui::button(
            theme,
            "daemon-add-project",
            "Add project",
            ButtonTone::Neutral,
            !host.is_live(),
            move || plus(ViewAction::AddProject),
        ))
        .child(ui::button(
            theme,
            "daemon-activity",
            "Activity",
            ButtonTone::Quiet,
            false,
            move || {
                activity(ViewAction::Navigate(Screen::Settings(
                    SettingsPage::DaemonActivity,
                )));
            },
        ))
        .build()
}

fn setup(host: &HostData, now: Timestamp, theme: &ArtisanTheme, emit: &Emit) -> Option<Element> {
    use artisan_api::daemon::{Availability, Role};
    if !host.is_live() {
        return None;
    }
    let settings = &host.settings;
    let assignment = settings
        .daemon_profile()
        .assignment(&ProjectId::scratch(), Role::Personal);
    let catalog = host.daemon_catalog(Role::Personal, now);
    let Err(issue) = catalog.choose(&assignment, settings.default_engine_config()) else {
        return None;
    };
    let (page, detail) = match issue {
        Availability::SignedOut { engine } => (
            SettingsPage::Engine(engine),
            format!(
                "Sign in to {} or choose a different model.",
                engine.display_name()
            ),
        ),
        Availability::Missing => (
            SettingsPage::DaemonModels,
            "Enable an engine and sign in to start chatting.".to_owned(),
        ),
        Availability::Metered
        | Availability::Exhausted
        | Availability::CoolingDown
        | Availability::Images
        | Availability::Reserved
        | Availability::Paused
        | Availability::DailyLimit => (SettingsPage::DaemonModels, issue.to_string()),
    };
    let send = Rc::clone(emit);
    let button = ui::button(
        theme,
        "daemon-home-setup",
        "Set up models",
        ButtonTone::Neutral,
        false,
        move || send(ViewAction::Navigate(Screen::Settings(page))),
    );
    Some(ui::card(
        theme,
        vec![ui::row(theme, "Personal chat", detail, Some(button))],
    ))
}

fn recent(core: &Core, theme: &ArtisanTheme, emit: &Emit) -> Option<Element> {
    let mut projects = crate::sidebar::grouping::conversations(core);
    projects.sort_by_key(|item| {
        std::cmp::Reverse(
            item.host
                .settings
                .daemon_board()
                .last_message
                .get(item.id)
                .copied(),
        )
    });
    let rows = projects
        .into_iter()
        .take(3)
        .map(|item| {
            let id = item.id.conversation();
            let disabled = !item.host.can_open_conversation(&id);
            let key = format!("daemon-resume-{}-{id}", item.host.id);
            let action = open(item.host, id);
            let send = Rc::clone(emit);
            let button = ui::button(theme, key, "Open", ButtonTone::Quiet, disabled, move || {
                send(action.clone());
            });
            let mark = Mark::of(item.host, item.id, theme.colors.mode);
            ui::block(
                Container::row()
                    .spaced(Space::S8)
                    .style(Style::new().align(AlignItems::CENTER))
                    .child(mark.view(theme.colors.text))
                    .child(
                        Container::row()
                            .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
                            .child(ui::label(theme, item.label))
                            .build(),
                    )
                    .child(button)
                    .build(),
            )
        })
        .collect::<Vec<_>>();
    section(theme, "Recent projects", rows)
}

pub(super) fn home(
    core: &Core,
    host: &HostData,
    theme: &ArtisanTheme,
    clearance: super::duo::Clearance,
    emit: &Emit,
    quote: &Draft,
) -> Element {
    let waiting = pending(core, theme, emit);
    let items = briefing(core, host, theme, emit, quote);
    let empty = waiting.is_empty() && items.is_empty();
    let name = &host.settings.daemon_profile().name;
    let recent = if empty {
        recent(core, theme, emit)
    } else {
        None
    };
    let caught_up = empty
        && core.hosts().any(|(_, host)| {
            host.switch(crate::core::HostSwitch::Daemon)
                && host.settings.daemon_board().briefing.is_some()
        });
    let title = if caught_up {
        "You’re caught up".to_owned()
    } else if empty {
        format!("Message {name} to get started")
    } else {
        "Home".to_owned()
    };
    let welcome = if recent.is_some() {
        "Open a project to pick up work. Updates and decisions will appear here."
    } else {
        "Ask a question or add a project. Each project gets one conversation."
    };
    let header = ui::stack(Space::S8)
        .child(
            TextRole::Heading
                .text(theme, title)
                .build()
                .role(aqua_core::Role::Heading(1)),
        )
        .children((empty && !caught_up).then(|| ui::desc(theme, welcome)))
        .children(
            (!host.is_live()).then(|| ui::desc(theme, "Offline. Showing the last saved updates.")),
        )
        .build();
    let content = ui::stack(Space::S24)
        .width(Length::Pct(100.0))
        .style(Style::new().max_width(Length::Px(super::view::CONVERSATION_WIDTH)))
        .child(header)
        .children(section(theme, "Needs you", waiting))
        .children(section(theme, "Latest updates", items))
        .children(setup(host, core.clock().timestamp(), theme, emit))
        .children(recent)
        .child(actions(host, theme, emit))
        .build();
    let space = if theme.form.phone() {
        Space::S12
    } else {
        Space::S24
    };
    let page = Container::column()
        .width(Length::Pct(100.0))
        .padded(space)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .child(content)
        .build();
    let stage = Scroll::new()
        .preserve_offset(true)
        .width(Length::Pct(100.0))
        .style(Style::new().flex_grow(1.0).min_height(Length::Pct(0.0)))
        .child(page)
        .build()
        .with_key("daemon-home");
    let strut = |height| (height > 0.0).then(|| Container::new().height(height).build());
    Container::column()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .children(strut(clearance.above))
        .child(stage)
        .children(strut(clearance.below))
        .build()
}
