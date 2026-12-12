use crate::core::Core;
use crate::sidebar::{
    controller::{SearchGap, Sidebar, TextSearchStatus},
    geometry::ThreadPane,
    view::{self, ViewAction},
};
use crate::ui::kit::{Button, ButtonSize, ButtonTone, Space, Spaced};
use crate::ui::page;
use crate::ui::theme::ArtisanTheme;
use aqua::pct;
use aqua_ui::element::Element;
use std::rc::Rc;

#[expect(
    clippy::too_many_lines,
    reason = "one inbox view: the offline note, both thread faces mid-flip, then other machines"
)]
pub(crate) fn view(
    sidebar: &Sidebar,
    titles: &super::projects::Titles,
    core: &Core,
    mut theme: ArtisanTheme,
    viewport: view::ThreadViewport,
    reduced: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    use crate::sidebar::faces::Face;
    use aqua::style::Style;
    use aqua::ui::Container;

    if !theme.colors.mode.is_dark() {
        theme.colors.text_muted = theme.colors.text_muted.animate_to(theme.colors.text, 0.08);
    }
    let away = sidebar
        .host_data(core)
        .filter(|host| crate::sidebar::machines::offline(host));
    let others = crate::sidebar::machines::others(sidebar, core, &theme, reduced, emit);
    let offline_note = away.map(|host| {
        crate::sidebar::machines::heading_line(
            &theme,
            "sidebar-machine-offline".to_owned(),
            crate::sidebar::machines::offline_line(host),
        )
    });
    if away.is_some() {
        theme = crate::sidebar::machines::greyed(&theme);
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
    let panels = turn.panels(now, crate::frame::sidebar::OPEN_WIDTH);
    let panel = |side: Face, transform: aqua_core::Transform2D, opacity: f32| {
        let lists = sidebar
            .host_data(core)
            .map(|host| sidebar.lists.for_face(host, side))
            .unwrap_or_default();
        let mut entries = crate::sidebar::geometry::face_entries(&lists);
        for entry in &mut entries {
            if let crate::sidebar::geometry::Entry::Thread(row, _) = entry
                && row.matched.is_empty()
            {
                titles.reveal(&row.id, &mut row.title, now, reduced);
            }
        }
        let no_results = no_search_results(sidebar, core, entries.is_empty());
        let notices = face_states(sidebar, core, &theme, side, entries.is_empty(), emit);
        let pane = match side {
            Face::Working => ThreadPane::Inbox,
            Face::Settled => ThreadPane::Settled,
        };
        let visuals = sidebar.thread_visual_factory(&theme, reduced);
        let list = view::thread_entries_view(
            sidebar,
            core,
            &theme,
            viewport,
            entries,
            pane,
            visuals,
            Rc::clone(emit),
        );
        let layer = Container::column()
            .styles([grow
                .clone()
                .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .transform(transform)
                .opacity(opacity)])
            .children(list)
            .children(no_results.then(|| {
                Container::column()
                    .styles([Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), None)])
                    .child(guidance(
                        &theme,
                        "No search results found.".to_owned(),
                        None,
                    ))
                    .build()
            }))
            .children((!notices.is_empty()).then(|| {
                Container::column()
                    .style(viewport.content_style())
                    .children(notices)
                    .build()
            }))
            .children((side == face).then(|| {
                sidebar.threads_edges.band(
                    "sidebar-threads-edge-top",
                    crate::ui::scroll_edge::Edge::Top,
                    theme.colors.frame,
                )
            }))
            .children((side == face).then(|| {
                sidebar.threads_edges.band(
                    "sidebar-threads-edge-bottom",
                    crate::ui::scroll_edge::Edge::Bottom,
                    theme.colors.frame,
                )
            }))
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
        .children(offline_note)
        .child(view::thread_face_keys(sidebar, area, Rc::clone(emit)))
        .children(others)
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

fn guidance(theme: &ArtisanTheme, text: String, action: Option<Element>) -> Element {
    aqua_ui::element::Container::column()
        .spaced(Space::S8)
        .padded(Space::S12)
        .child(page::note(theme, text).build())
        .children(action)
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
    let lists = &sidebar.lists;
    let empty = lists.inbox.is_empty() && lists.history.is_empty() && lists.hits.is_empty();
    face_states(
        sidebar,
        core,
        theme,
        crate::sidebar::faces::Face::Working,
        empty,
        emit,
    )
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
    face: crate::sidebar::faces::Face,
    empty: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let mut states = notices_and_guidance(sidebar, core, theme, face, empty, emit);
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
            None,
        )
    }));
    states
}

fn notices_and_guidance(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    face: crate::sidebar::faces::Face,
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
    let Some(host) = host.filter(|_| empty && states.is_empty()) else {
        return states;
    };
    if !sidebar.search.borrow().text().trim().is_empty() {
        return states;
    }
    states.push(if !host.thread_page(false).is_loaded() {
        guidance(theme, "Loading threads…".to_owned(), None)
    } else if face == crate::sidebar::faces::Face::Settled {
        guidance(theme, "No settled threads.".to_owned(), None)
    } else {
        guidance(
            theme,
            "No threads yet.".to_owned(),
            Some(button(
                "sidebar-empty-new-thread",
                theme,
                "New thread",
                ViewAction::NewThread(None),
                emit,
            )),
        )
    });
    states
}

pub fn history_height(
    theme: &ArtisanTheme,
    viewport: f32,
    inbox: f32,
    history: f32,
    fraction: f32,
) -> f32 {
    let available = (viewport - crate::sidebar::geometry::history_height(theme)).max(0.0);
    (available - inbox)
        .max(available * 0.5)
        .min(available)
        .min(history)
        * fraction.clamp(0.0, 1.0)
}
