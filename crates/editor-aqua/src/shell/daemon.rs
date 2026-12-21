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
use artisan_api::{ProjectId, ThreadId, daemon::board::Entry};
use std::{cell::RefCell, rc::Rc};

type Emit = Rc<dyn Fn(ViewAction)>;

#[derive(Debug)]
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

fn label(host: &HostData, project: &ProjectId) -> String {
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

fn update(host: &HostData, entry: &Entry, theme: &ArtisanTheme, emit: &Emit) -> Element {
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
    let navigate = open(host, id.clone());
    let actions = Rc::clone(emit);
    let draft = Rc::clone(quote);
    let owner = host.id.clone();
    let instance = host.instance();
    let title = thread.title.as_deref().unwrap_or("Conversation");
    let topic = format!("{title} (thread {})", thread.id);
    let ready = host.can_open_conversation(&id);
    let chat = ui::button(
        theme,
        "daemon-discuss",
        "Discuss in chat",
        ButtonTone::Primary,
        !ready,
        move || {
            *draft.borrow_mut() = Some(Quote {
                host: owner.clone(),
                instance,
                thread: id.clone(),
                text: topic.clone(),
            });
            actions(navigate.clone());
        },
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

fn briefing(core: &Core, theme: &ArtisanTheme, emit: &Emit) -> (Vec<Element>, String) {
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
    let mut rows = Vec::new();
    let mut context = Vec::new();
    for (host, entry, _) in entries.into_iter().take(6) {
        let name = label(host, &entry.project);
        let id = &entry.source.item;
        let thread = &entry.source.thread;
        context.push(format!("{name} · {} ({thread}/{id})", entry.text));
        rows.push(update(host, entry, theme, emit));
    }
    (rows, context.join("\n"))
}

fn section(theme: &ArtisanTheme, title: &str, rows: Vec<Element>) -> Option<Element> {
    (!rows.is_empty()).then(|| {
        ui::stack(Space::S8)
            .child(TextRole::Title.text(theme, title).build())
            .child(ui::card(theme, rows))
            .build()
    })
}

fn actions(
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Emit,
    quote: &Draft,
    text: String,
) -> Element {
    let personal = ProjectId::scratch().conversation();
    let name = &host.settings.daemon_profile().name;
    let key = host.id.clone();
    let instance = host.instance();
    let ready = host.can_open_conversation(&personal);
    let ask = if text.is_empty() {
        format!("Message {name}")
    } else {
        format!("Ask {name}")
    };
    let draft = Rc::clone(quote);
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
            move || {
                if !text.is_empty() {
                    *draft.borrow_mut() = Some(Quote {
                        host: key.clone(),
                        instance,
                        thread: personal.clone(),
                        text: text.clone(),
                    });
                }
                send(ViewAction::OpenThread {
                    host: key.clone(),
                    instance,
                    thread: personal.clone(),
                });
            },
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

pub(super) fn home(
    core: &Core,
    host: &HostData,
    theme: &ArtisanTheme,
    clearance: super::duo::Clearance,
    emit: &Emit,
    quote: &Draft,
) -> Element {
    let waiting = pending(core, theme, emit);
    let (items, summary) = briefing(core, theme, emit);
    let empty = waiting.is_empty() && items.is_empty();
    let name = &host.settings.daemon_profile().name;
    let title = if empty {
        format!("Message {name} to get started")
    } else {
        "Home".to_owned()
    };
    let welcome = if host
        .projects
        .values()
        .any(|project| !project.removed && !project.id.is_scratch())
    {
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
        .children(empty.then(|| ui::desc(theme, welcome)))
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
        .child(actions(host, theme, emit, quote, summary))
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
