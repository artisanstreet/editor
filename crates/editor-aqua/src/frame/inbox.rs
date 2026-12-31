use super::search::Layout;
use crate::core::Core;
use crate::sidebar::{
    controller::{SearchGap, Sidebar, TextSearchStatus},
    geometry::{Entries, ThreadPane},
    view::{self, ViewAction},
};
use crate::ui::kit::{Button, ButtonSize, ButtonTone, Space, Spaced};
use crate::ui::page;
use crate::ui::theme::ArtisanTheme;
use aqua::pct;
use aqua_ui::element::Element;
use std::rc::Rc;

#[derive(Clone, Copy)]
pub(crate) enum Pane<'a> {
    Rail(&'a crate::core::HostData),
    List(view::ThreadViewport),
}

pub(crate) struct Layers<'a> {
    pub(crate) pane: Pane<'a>,
    pub(crate) notices: super::notice_stack::Stacks,
}

#[expect(
    clippy::too_many_lines,
    reason = "one inbox view includes connection notices and both thread faces mid-flip"
)]
pub(crate) fn view(
    sidebar: &Sidebar,
    titles: &super::projects::Titles,
    core: &Core,
    mut theme: ArtisanTheme,
    Layers { pane, notices }: Layers<'_>,
    reduced: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    use crate::sidebar::faces::Face;
    use aqua::style::Style;
    use aqua::ui::Container;

    if !theme.colors.mode.is_dark() {
        theme.colors.text_muted = theme.colors.text_muted.animate_to(theme.colors.text, 0.08);
    }
    let viewport = match pane {
        Pane::Rail(host) => {
            return conversations(core, host, &theme, emit, Layout::Rail).with_key(view::ROOT_KEY);
        }
        Pane::List(viewport) => viewport,
    };
    let spacer = |stack: &Option<super::notice_stack::Stack>| {
        stack.as_ref().map(|stack| {
            Container::new()
                .height(stack.reserved)
                .styles([Style::new().flex_shrink(0.0)])
                .build()
        })
    };
    let above = spacer(&notices.drafts);
    let below = spacer(&notices.offline);
    let floating = [notices.drafts, notices.offline]
        .into_iter()
        .flatten()
        .map(|stack| stack.overlay);
    if sidebar.search.borrow().text().trim().is_empty()
        && let Some(host) = core.daemon_host()
    {
        return Container::column()
            .styles([Style::new().flex_grow(1.0).min_height(pct(0.0))])
            .children(above)
            .child(conversations(core, host, &theme, emit, Layout::Expanded))
            .children(below)
            .children(floating)
            .build()
            .with_key(view::ROOT_KEY);
    }
    let now = core.clock().now();
    let turn = if reduced {
        crate::sidebar::faces::Turn::Rest(sidebar.thread_turn.origin())
    } else {
        sidebar.thread_turn
    };
    let face = turn.face(now);
    let settled = face == Face::Settled;
    let grow = Style::new()
        .flex_grow(1.0)
        .min_width(pct(0.0))
        .min_height(pct(0.0));
    let typed = Rc::new(titles.typing(now, reduced));
    let panels = turn.panels(now, crate::frame::sidebar::OPEN_WIDTH);
    let panel = |side: Face, transform: aqua_core::Transform2D, opacity: f32| {
        let entries = sidebar
            .host_data(core)
            .map(|host| sidebar.lists.entries(host, side));
        let empty = entries.as_ref().is_none_or(Entries::is_empty);
        let no_results = no_search_results(sidebar, core, empty);
        let notices = face_states(sidebar, core, &theme, empty, emit);
        let pane = match side {
            Face::Working => ThreadPane::Inbox,
            Face::Settled => ThreadPane::Settled,
        };
        let list = entries.and_then(|entries| {
            view::thread_entries_view(
                sidebar,
                core,
                &theme,
                view::ShownThreads {
                    viewport,
                    entries,
                    pane,
                    reduced_motion: reduced,
                    typed: Rc::clone(&typed),
                },
                Rc::clone(emit),
            )
        });
        let bands = (side == face).then(|| {
            [
                sidebar.threads_edges.band(
                    "sidebar-threads-edge-top",
                    crate::ui::scroll_edge::Edge::Top,
                    theme.colors.frame,
                ),
                sidebar.threads_edges.band(
                    "sidebar-threads-edge-bottom",
                    crate::ui::scroll_edge::Edge::Bottom,
                    theme.colors.frame,
                ),
            ]
        });
        let (list_height, notices) = if notices.is_empty() {
            (grow.clone(), None)
        } else {
            (
                Style::new().flex_shrink(1.0).min_height(pct(0.0)),
                Some(
                    Container::column()
                        .style(viewport.content_style().flex_shrink(0.0))
                        .children(notices)
                        .build(),
                ),
            )
        };
        let layer = Container::column()
            .styles([grow
                .clone()
                .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .transform(transform)
                .opacity(opacity)])
            .child(
                Container::column()
                    .styles([list_height])
                    .children(list)
                    .children(bands.into_iter().flatten())
                    .build(),
            )
            .children(no_results.then(|| {
                Container::column()
                    .styles([Style::new().absolute_at(
                        Some(0.0),
                        Some(viewport.top),
                        Some(0.0),
                        None,
                    )])
                    .child(guidance(&theme, "No search results found.".to_owned()))
                    .build()
            }))
            .children(notices)
            .build();
        if side == face {
            layer
        } else {
            layer.exclude_from_hit_testing().aria_hidden()
        }
    };
    let area = Container::column()
        .styles([grow.clone().clip(true), viewport.frame_style()])
        .children(
            panels
                .into_iter()
                .flatten()
                .map(|(side, transform, opacity)| panel(side, transform, opacity)),
        )
        .build()
        .with_key("sidebar-threads-hover-surface")
        .debug_selector("sidebar-threads-hover-surface")
        .role(aqua_core::Role::Group)
        .aria_label(if settled {
            "Settled threads"
        } else {
            "Working threads"
        })
        .aria_description(
            "Drag horizontally or use the left and right arrow keys to flip the list.",
        )
        .focusable(true);
    Container::column()
        .styles([Style::new()
            .flex_grow(1.0)
            .min_width(pct(0.0))
            .min_height(pct(0.0))])
        .children(above)
        .child(view::thread_face_keys(sidebar, area, Rc::clone(emit)))
        .children(below)
        .children(floating)
        .build()
        .with_key(view::ROOT_KEY)
}

fn button(
    key: &str,
    theme: &ArtisanTheme,
    label: &str,
    action: ViewAction,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let emit = Rc::clone(emit);
    Button::text(key, *theme, ButtonTone::Neutral, label)
        .size(ButtonSize::Sm)
        .on_activate(move |_| emit(action.clone()))
        .build()
}

fn guidance(theme: &ArtisanTheme, text: String) -> Element {
    aqua_ui::element::Container::column()
        .padded(Space::S12)
        .child(page::note(theme, text).build())
        .build()
}

fn actionable_notice(
    theme: &ArtisanTheme,
    problem: &crate::core::Problem,
    id: &'static str,
    label: &'static str,
    action: ViewAction,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    crate::ui::kit::ProblemNotice::new(format!("{id}-problem"), *theme, problem)
        .action(button(id, theme, label, action, emit))
        .build()
}

pub fn states(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    face_states(sidebar, core, theme, sidebar.lists.is_empty(), emit)
}

#[must_use]
pub fn no_search_results(sidebar: &Sidebar, core: &Core, empty: bool) -> bool {
    empty
        && !sidebar.search.borrow().text().trim().is_empty()
        && sidebar.text_search_status() == TextSearchStatus::Idle
        && sidebar
            .host_data(core)
            .is_some_and(|host| host.is_live() && host.thread_page(false).is_loaded())
}

fn face_states(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    empty: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let mut states = notices_and_guidance(sidebar, core, theme, empty, emit);
    states.extend(sidebar.text_search_gap().map(|gap| {
        guidance(
            theme,
            match gap {
                SearchGap::Indexing => {
                    "Forge is still indexing older messages, so some may be missing."
                }
                SearchGap::Incomplete => {
                    "Forge couldn't finish indexing older messages, so some may be missing until it restarts."
                }
            }
            .to_owned(),
        )
    }));
    states
}

fn notices_and_guidance(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    empty: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let mut states = Vec::new();
    if let TextSearchStatus::Failed(problem) = sidebar.text_search_status() {
        states.push(actionable_notice(
            theme,
            problem,
            "sidebar-search-retry",
            "Try again",
            ViewAction::Search,
            emit,
        ));
    }
    let host = sidebar.host_data(core).filter(|host| host.is_live());
    if let Some(message) = host.and_then(|host| host.rollback_notice().message()) {
        states.push(actionable_notice(
            theme,
            &message,
            "sidebar-rollback-dismiss",
            "Dismiss",
            ViewAction::DismissRollbackNotice,
            emit,
        ));
    }
    if let Some(error) = host.and_then(|host| host.thread_page(false).error()) {
        states.push(actionable_notice(
            theme,
            error,
            "sidebar-threads-retry",
            "Try again",
            ViewAction::RetryThreads,
            emit,
        ));
    }
    if host.is_some_and(crate::core::HostData::project_icons_failed) {
        states.push(actionable_notice(
            theme,
            &crate::core::Problem::new("Some project icons didn't load."),
            "sidebar-metadata-retry",
            "Try again",
            ViewAction::RetryProjectIcons,
            emit,
        ));
    }
    if let Some(error) = &sidebar.error {
        states.push(actionable_notice(
            theme,
            error,
            "sidebar-error-dismiss",
            "Dismiss",
            ViewAction::DismissError,
            emit,
        ));
    }
    if empty
        && states.is_empty()
        && sidebar.search.borrow().text().trim().is_empty()
        && host.is_some_and(|host| !host.thread_page(false).is_loaded())
    {
        states.push(guidance(theme, "Loading threads…".to_owned()));
    }
    states
}

pub(super) fn avatar(
    theme: &ArtisanTheme,
    project: &artisan_api::ProjectId,
    mark: &crate::ui::project_mark::Mark,
    (icon, look): (artisan_api::daemon::Avatar, artisan_api::daemon::Appearance),
    size: crate::ui::kit::IconSize,
) -> Element {
    use artisan_api::daemon::Avatar;
    use editor_assets::AssetId;
    if project.is_scratch() {
        let glyph = match icon {
            Avatar::Studio => return editor_ui::companion::view(look, size.px().max(24.)),
            Avatar::Robot => AssetId::TABLER_BOT_ID,
            Avatar::Sun => AssetId::TABLER_SUN,
            Avatar::Moon => AssetId::TABLER_MOON,
            Avatar::User => AssetId::TABLER_USER,
            Avatar::Bolt => AssetId::TABLER_BOLT_FILLED,
        };
        size.glyph(glyph, theme.colors.link.to_reference_paint())
    } else {
        mark.view(theme.colors.text)
    }
}

fn conversation_row(
    core: &Core,
    (host, project): (&crate::core::HostData, &artisan_api::ProjectId),
    ready: bool,
    label: String,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
    layout: Layout,
) -> Element {
    use crate::ui::kit::{RowItem, Surface, TextRole, Tooltip};
    use aqua_ui::element::Container;
    use aqua_ui::style::Style;
    let id = project.conversation();
    let selected = matches!(core.workspace_screen(),crate::core::Screen::Thread{host:owner, thread} if *owner==host.id && *thread==id);
    let mark = crate::ui::project_mark::Mark::of(host, project, theme.colors.mode);
    let available = host.threads.get(&id);
    let action = ViewAction::OpenThread {
        host: host.id.clone(),
        instance: host.instance(),
        thread: id.clone(),
    };
    let emit = Rc::clone(emit);
    let profile = host.settings.daemon_profile();
    let icon = avatar(
        theme,
        project,
        &mark,
        (profile.avatar, profile.appearance),
        crate::ui::kit::IconSize::Md,
    );
    let indicator = available.and_then(|thread| {
        let state = if host.pending_worker(&id).is_some() {
            crate::sidebar::list::RowState::Waiting
        } else {
            crate::sidebar::list::row_state(host, thread)
        };
        crate::sidebar::row::indicator(theme, state)
    });
    let item = RowItem::new(
        format!("daemon-{}-{project}", host.id),
        *theme,
        crate::sidebar::geometry::TOGGLE,
        Surface::Inset,
        label.clone(),
    )
    .selected(selected)
    .disabled(!ready)
    .on_activate(move || emit(action.clone()));
    match layout {
        Layout::Expanded => {
            let mut row = item.leading(icon);
            if let Some(dot) = indicator {
                row = row.trailing(dot);
            }
            row.build()
        }
        Layout::Rail => {
            let theme = *theme;
            item.body(
                Container::new()
                    .width(pct(100.0))
                    .style(
                        Style::new()
                            .justify(aqua_ui::JustifyContent::CENTER)
                            .align(aqua_ui::AlignItems::CENTER),
                    )
                    .child(icon)
                    .children(indicator.map(|dot| {
                        dot.style(Style::new().absolute_at(None, Some(0.0), Some(0.0), None))
                    }))
                    .build(),
            )
            .hint(move || {
                Surface::Tooltip(Tooltip::Brief).build(
                    &theme,
                    vec![TextRole::Label.text(&theme, label.clone()).build()],
                )
            })
            .build()
        }
    }
}

fn conversations(
    core: &Core,
    host: &crate::core::HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
    layout: Layout,
) -> Element {
    use crate::ui::kit::TextRole;
    use aqua_ui::element::{Container, Scroll};
    use aqua_ui::style::{Length, Style};
    use artisan_api::ProjectId;

    let rows = crate::sidebar::grouping::conversations(core)
        .into_iter()
        .map(|item| {
            let row = conversation_row(
                core,
                (item.host, item.id),
                item.ready(),
                item.label,
                theme,
                emit,
                layout,
            );
            view::project_actions(row, &item.group.key, item.group.label, emit)
        });
    let grow = Style::new().flex_grow(1.0).min_height(Length::Px(0.0));
    let personal = ProjectId::scratch();
    let ready = crate::sidebar::grouping::personal_ready(core, host);
    let pending = matches!(layout, Layout::Expanded) && !ready;
    Container::column()
        .style(grow.clone())
        .spaced(Space::S8)
        .child(conversation_row(
            core,
            (host, &personal),
            ready,
            host.settings.daemon_profile().name.clone(),
            theme,
            emit,
            layout,
        ))
        .children(pending.then(|| {
            TextRole::Caption
                .text(
                    theme,
                    if host.is_live() {
                        "Preparing conversations…"
                    } else {
                        "Waiting for a connection…"
                    },
                )
                .build()
        }))
        .child(
            Scroll::new()
                .layout("column")
                .preserve_offset(true)
                .style(grow)
                .child(Container::column().spaced(Space::S4).children(rows).build())
                .build()
                .with_key("daemon-projects"),
        )
        .build()
}
