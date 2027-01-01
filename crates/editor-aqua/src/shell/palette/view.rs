use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use aqua_core::{InputEvent, Key, Modifiers, NamedKey};
use aqua_ui::{
    element::{Container, Element, Scroll},
    input::{EventPhase, InputKind, InputResponse, RoutedInput},
    style::{Length, Style},
};

use super::{Detail, Palette, SearchProblem};
use crate::{
    core::{Screen, SettingsPage},
    ui::{
        kit::{
            Button, ButtonSize, ButtonTone, Density, Divider, IconSize, Row, RowItem, Space,
            Spaced, Surface, TextRole,
        },
        scroll_edge::{Edge, EdgePaint, EdgeSurface, ScrollEdges},
        text::{
            Editor, Mode,
            mount::{EditorController, EditorEvent},
        },
        theme::ArtisanTheme,
    },
};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
const QUERY_KEY: &str = "command-palette-query";
const RESULTS_KEY: &str = "command-palette-results";
const CLEARANCE: Space = Space::S12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    QueryChanged(String),
    PresentationChanged,
    Up,
    Down,
    Submit,
    Select(Screen),
    RetrySearch,
    Dismiss,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub(crate) session: u64,
    pub(crate) action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Reveal(usize),
    Search(String),
    Close(Option<Screen>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub(crate) changed: bool,
    pub(crate) effect: Effect,
}

pub struct PaletteView {
    editor: EditorController,
    edges: ScrollEdges,
    session: u64,
    active: Rc<Cell<bool>>,
}

impl std::fmt::Debug for PaletteView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaletteView").finish_non_exhaustive()
    }
}

impl PaletteView {
    pub(crate) fn new(palette: &Palette, emit: Rc<dyn Fn(Event)>) -> Self {
        let session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let active = Rc::new(Cell::new(true));
        let query = Rc::new(RefCell::new(Editor::new(&palette.query, Mode::SingleLine)));
        let weak_query = Rc::downgrade(&query);
        let weak_active = Rc::downgrade(&active);
        let editor = EditorController::from_shared(query, move |event| {
            if !weak_active.upgrade().is_some_and(|active| active.get()) {
                return;
            }
            let action = match event {
                EditorEvent::Changed => {
                    let Some(query) = weak_query.upgrade() else {
                        return;
                    };
                    Action::QueryChanged(query.borrow().text().to_owned())
                }
                EditorEvent::PresentationChanged => Action::PresentationChanged,
                EditorEvent::Submitted | EditorEvent::CommandSubmitted => Action::Submit,
                EditorEvent::SelectionChanged { .. }
                | EditorEvent::List(_)
                | EditorEvent::PastedFiles { .. } => return,
            };
            emit(Event { session, action });
        });
        Self {
            editor,
            edges: ScrollEdges::default(),
            session,
            active,
        }
    }

    pub(crate) fn session(&self) -> u64 {
        self.session
    }

    pub(crate) fn close(&self) {
        self.active.set(false);
    }

    pub(crate) fn focus_query(&self, app: &mut aqua::UiApp) -> bool {
        self.active.get() && app.focus_key(QUERY_KEY)
    }

    pub(crate) fn sync_query(&self, app: &mut aqua::UiApp) -> bool {
        if !self.active.get() {
            return false;
        }
        let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(QUERY_KEY));
        app.tree()
            .sole_node_with_key(hash)
            .is_some_and(|node| self.editor.sync(app.tree_mut(), node))
    }

    pub(crate) fn dispatch(&self, palette: &mut Palette, event: Event) -> Outcome {
        if !self.active.get() || event.session != self.session {
            return Outcome {
                changed: false,
                effect: Effect::None,
            };
        }
        match event.action {
            Action::QueryChanged(query) => {
                if palette.query == query {
                    Outcome {
                        changed: false,
                        effect: Effect::None,
                    }
                } else {
                    Outcome {
                        changed: true,
                        effect: Effect::Search(query),
                    }
                }
            }
            Action::PresentationChanged => Outcome {
                changed: true,
                effect: Effect::None,
            },
            Action::Up => {
                let before = palette.highlighted;
                palette.up();
                Outcome {
                    changed: before != palette.highlighted,
                    effect: Effect::Reveal(palette.highlighted),
                }
            }
            Action::Down => {
                let before = palette.highlighted;
                palette.down();
                Outcome {
                    changed: before != palette.highlighted,
                    effect: Effect::Reveal(palette.highlighted),
                }
            }
            Action::Submit => Outcome {
                changed: true,
                effect: Effect::Close(palette.selected().cloned()),
            },
            Action::Select(screen) => Outcome {
                changed: true,
                effect: Effect::Close(Some(screen)),
            },
            Action::RetrySearch => Outcome {
                changed: true,
                effect: Effect::Search(palette.query.clone()),
            },
            Action::Dismiss => Outcome {
                changed: true,
                effect: Effect::Close(None),
            },
        }
    }

    pub(crate) fn results(&self, theme: &ArtisanTheme) -> EdgeSurface<'_> {
        let color = crate::ui::chrome::card::Surfaces::of(theme).inner;
        EdgeSurface {
            edges: &self.edges,
            scroller: RESULTS_KEY,
            top: "command-palette-top",
            bottom: "command-palette-bottom",
            top_color: color,
            bottom_color: color,
            paint: EdgePaint::Gradient,
        }
    }

    fn entries(
        &self,
        palette: &Palette,
        core: &crate::core::Core,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(Event)>,
    ) -> Scroll {
        let mut content = Scroll::new()
            .style(Style::new().column().min_height(Length::Px(0.0)))
            .preserve_offset(palette.highlighted != 0);
        if let Some(problem) = palette.search_error {
            let callback = guarded(self.session, &self.active, Rc::clone(emit));
            content = content.child(search_notice(theme, problem, callback));
        }
        if palette.searching() {
            content = content.child(caption(theme, "Searching threads…".to_owned()));
        } else if palette.entries.is_empty() && !palette.query.trim().is_empty() {
            content = content.child(
                Container::column()
                    .spaced(Space::S6)
                    .style(Style::new().align(aqua_ui::AlignItems::CENTER))
                    .padded(Space::S16)
                    .child(
                        TextRole::LabelStrong
                            .text(
                                theme,
                                format!("Nothing matches “{}”.", palette.query.trim()),
                            )
                            .build(),
                    )
                    .child(caption(
                        theme,
                        "Try a different thread title or command.".to_owned(),
                    ))
                    .build(),
            );
        }
        let grouped = palette
            .entries
            .windows(2)
            .any(|pair| section(&pair[0].screen) != section(&pair[1].screen));
        let mut previous = None;
        for (index, entry) in palette.entries.iter().enumerate() {
            let group = section(&entry.screen);
            if grouped && previous != Some(group) {
                if previous.is_some() {
                    content = content.child(Container::new().height(Space::S16.px()).build());
                }
                content = content.child(
                    RowItem::new(group, *theme, Row::ListHeading, Surface::Inset, group)
                        .body(
                            TextRole::Caption
                                .strong_text(theme, group)
                                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                                .build(),
                        )
                        .build()
                        .role(aqua_core::Role::Heading(2)),
                );
                previous = Some(group);
            }
            let screen = entry.screen.clone();
            let callback = guarded(self.session, &self.active, Rc::clone(emit));
            content = content.child(
                row(theme, core, index, entry, palette)
                    .on_activate(move || callback(Action::Select(screen.clone())))
                    .build(),
            );
        }
        content
    }

    pub(crate) fn content(
        &self,
        palette: &Palette,
        core: &crate::core::Core,
        theme: &ArtisanTheme,
        emit: Rc<dyn Fn(Event)>,
    ) -> Element {
        let query = self.editor.element_with_notice_keyed(
            QUERY_KEY,
            Mode::SingleLine,
            theme,
            "Search threads and commands",
            true,
            false,
        );
        let query = Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(aqua_ui::AlignItems::CENTER))
            .child(IconSize::Md.glyph(
                editor_assets::AssetId::TABLER_SEARCH,
                theme.colors.text_muted.to_reference_paint(),
            ))
            .child(
                Container::column()
                    .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                    .child(query)
                    .build(),
            )
            .build();
        let content = self.entries(palette, core, theme, &emit);
        let callback = guarded(self.session, &self.active, emit);
        let results = self.results(theme);
        let band = Style::new().height(Length::Px(CLEARANCE.px()));
        Container::column()
            .style(Style::new().min_height(Length::Px(0.0)))
            .spaced(Space::S4)
            .child(
                Surface::Field
                    .build(theme, vec![query])
                    .style(Style::new().flex_shrink(0.0)),
            )
            .child(
                Divider::Rule
                    .build(theme, Surface::Inset.padding_px() + Space::S6.px())
                    .style(Style::new().flex_shrink(0.0)),
            )
            .child(
                Container::column()
                    .style(Style::new().min_height(Length::Px(0.0)))
                    .child(content.build().with_key(results.scroller))
                    .child(
                        self.edges
                            .band(results.top, Edge::Top, results.top_color)
                            .style(band.clone()),
                    )
                    .child(
                        self.edges
                            .band(results.bottom, Edge::Bottom, results.bottom_color)
                            .style(band),
                    )
                    .build(),
            )
            .build()
            .on_input(InputKind::KeyDown, EventPhase::Capture, move |event| {
                let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                    return InputResponse::default();
                };
                if key.modifiers != Modifiers::default() {
                    return InputResponse::default();
                }
                let action = match key.key {
                    Key::Named(NamedKey::Escape) => Action::Dismiss,
                    Key::Named(NamedKey::Up) => Action::Up,
                    Key::Named(NamedKey::Down) => Action::Down,
                    Key::Char(_) | Key::Named(_) => return InputResponse::default(),
                };
                callback(action);
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            })
    }
}

impl Drop for PaletteView {
    fn drop(&mut self) {
        self.close();
    }
}

pub(crate) fn reveal(ui: &mut aqua::UiApp, index: usize) {
    use crate::shell::wheel::keyed_node;

    if let Some(results) = keyed_node(ui, RESULTS_KEY)
        && let Some(node) = keyed_node(ui, &row_key(index))
        && let Some(view) = ui.tree().visual_rect(results)
        && let Some(row) = ui.tree().visual_rect(node)
        && let Some(mut offset) = ui.tree().scroll_offset(results)
    {
        let gap = CLEARANCE.px().min(((view.h - row.h) * 0.5).max(0.0));
        let above = row.y - view.y - gap;
        let below = row.bottom() - view.bottom() + gap;
        offset.y += above.min(0.0) + below.max(0.0);
        ui.tree_mut().scroll_to(results, offset);
    }
}

fn row_key(index: usize) -> String {
    format!("command-palette-result-{index}")
}

fn section(screen: &Screen) -> &'static str {
    match screen {
        Screen::Settings(_) => "Settings",
        Screen::Thread { .. } => "Recent threads",
        Screen::Home
        | Screen::NewThread { .. }
        | Screen::Marketplace
        | Screen::Computers
        | Screen::RemoteDesktop { .. }
        | Screen::Usage => "Commands",
    }
}

fn split_match<'a>(label: &'a str, query: &str) -> Option<(&'a str, &'a str, &'a str)> {
    if query.is_empty() {
        return None;
    }
    let needle = query.to_lowercase();
    label.char_indices().find_map(|(start, _)| {
        let end = start + query.len();
        let matched = label.get(start..end)?;
        let same = matched
            .chars()
            .flat_map(char::to_lowercase)
            .eq(needle.chars());
        if same {
            Some((label.get(..start)?, matched, label.get(end..)?))
        } else {
            None
        }
    })
}

fn project_label(theme: &ArtisanTheme, label: &str) -> Element {
    let mut text = TextRole::Caption.text(theme, label.to_owned());
    if let Some(slash) = label.rfind('/') {
        let (owner, name) = label.split_at(slash + 1);
        let muted = theme.colors.text_muted.to_reference_text_color();
        text = text.spans(vec![
            aqua_text::StyledSpan::new(owner, TextRole::Caption.style(theme)).hsl_color([
                muted.hue_degrees,
                muted.saturation,
                muted.lightness,
                muted.alpha,
            ]),
            aqua_text::StyledSpan::new(name, TextRole::Caption.style(theme)),
        ]);
    }
    text.overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
        .style(Style::new().min_width(Length::Px(0.0)).text_wrap(false))
        .build()
}

fn glyph(theme: &ArtisanTheme, entry: &super::Entry) -> Element {
    use crate::core::SettingsSection;
    use crate::sidebar::rail::{Glyph, destination};
    use editor_assets::AssetId;

    let color = theme.colors.text_muted.to_reference_paint();
    let rail = |glyph| destination(glyph, color, IconSize::Md.px());
    let icon = |asset| IconSize::Md.glyph(asset, color);
    match entry.screen {
        Screen::Home => rail(Glyph::Home),
        Screen::NewThread { .. } if entry.detail == Detail::SwitchHost => rail(Glyph::Laptop),
        Screen::NewThread { .. } => rail(Glyph::Pen),
        Screen::Marketplace => rail(Glyph::Bag),
        Screen::Computers | Screen::RemoteDesktop { .. } => rail(Glyph::Laptop),
        Screen::Usage => rail(Glyph::Bars),
        Screen::Thread { .. } => icon(AssetId::TABLER_MESSAGE_CIRCLE),
        Screen::Settings(page) => icon(match page {
            SettingsPage::Section(SettingsSection::Appearance) => AssetId::TABLER_SUN,
            SettingsPage::Section(SettingsSection::Streaming) => AssetId::TABLER_FILE_TEXT,
            SettingsPage::Section(SettingsSection::ModelOptions) => AssetId::TABLER_BOT_ID,
            SettingsPage::Section(SettingsSection::Notifications) => AssetId::TABLER_BELL,
            SettingsPage::Section(SettingsSection::Performance) => AssetId::TABLER_RUN_SPRINT,
            SettingsPage::Account => AssetId::TABLER_USER,
            SettingsPage::Section(
                SettingsSection::Automation
                | SettingsSection::Assistance
                | SettingsSection::Archive
                | SettingsSection::Installation(_)
                | SettingsSection::Behaviour(_)
                | SettingsSection::Account(_)
                | SettingsSection::McpServers
                | SettingsSection::Skills
                | SettingsSection::Browser,
            )
            | SettingsPage::General
            | SettingsPage::Experiments
            | SettingsPage::Daemon
            | SettingsPage::DaemonModels
            | SettingsPage::DaemonActivity
            | SettingsPage::Hosts
            | SettingsPage::About
            | SettingsPage::Threads
            | SettingsPage::GlobalPrompt
            | SettingsPage::Memory
            | SettingsPage::Extensions
            | SettingsPage::Speech
            | SettingsPage::RemoteDesktops
            | SettingsPage::Engine(_) => AssetId::TABLER_SETTINGS,
        }),
    }
}

fn row(
    theme: &ArtisanTheme,
    core: &crate::core::Core,
    index: usize,
    entry: &super::Entry,
    palette: &Palette,
) -> RowItem {
    let label = entry.label.as_str();
    let mut row = RowItem::new(
        row_key(index),
        *theme,
        Row::ListItem(Density::Regular),
        Surface::Inset,
        label,
    )
    .nested(Surface::Inset.radius_px(), Space::S4.px())
    .leading(glyph(theme, entry))
    .selected(index == palette.highlighted);
    if let Some((before, matched, after)) = split_match(label, palette.query.trim()) {
        let style = TextRole::Label.style(theme);
        row = row.body(
            TextRole::Label
                .text(theme, label.to_owned())
                .spans(vec![
                    aqua_text::StyledSpan::new(before, style.clone()),
                    aqua_text::StyledSpan::new(matched, TextRole::Label.strong_style(theme)),
                    aqua_text::StyledSpan::new(after, style),
                ])
                .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                .style(Style::new().min_width(Length::Px(0.0)).text_wrap(false))
                .build(),
        );
    }
    match &entry.detail {
        Detail::Shortcut => {
            row.trailing(crate::ui::kit::shortcut(theme, entry.detail.search_text()))
        }
        Detail::Keywords(_)
            if matches!(
                (&entry.screen, core.daemon_enabled()),
                (Screen::Settings(SettingsPage::General), false)
                    | (Screen::Settings(SettingsPage::Daemon), true)
            ) =>
        {
            row.trailing(crate::ui::kit::shortcut(theme, "Ctrl+,"))
        }
        Detail::SwitchHost | Detail::Keywords(_) => row,
        Detail::Project(project) => {
            let Screen::Thread { host, .. } = &entry.screen else {
                unreachable!("invariant: project {project} belongs to a thread result");
            };
            let owner = core.host(host).unwrap_or_else(|| {
                panic!("invariant: palette project {project} belongs to active host {host}")
            });
            let label = crate::shell::daemon::label(owner, project);
            let mark = crate::ui::project_mark::Mark::of(owner, project, theme.colors.mode);
            row.trailing(
                Container::row()
                    .spaced(Space::S6)
                    .style(
                        Style::new()
                            .align(aqua_ui::AlignItems::CENTER)
                            .max_width(Length::Pct(50.0)),
                    )
                    .child(mark.sized(theme.colors.text_muted, IconSize::Lg))
                    .child(project_label(theme, &label))
                    .build(),
            )
        }
    }
}

fn search_notice(
    theme: &ArtisanTheme,
    problem: SearchProblem,
    callback: impl Fn(Action) + 'static,
) -> Element {
    let (text, label, action) = match problem {
        SearchProblem::NoForge => (
            "Connect to a Forge to search older threads.".to_owned(),
            "Forges",
            Action::Select(Screen::Settings(SettingsPage::Hosts)),
        ),
        SearchProblem::Unreachable(1) => (
            "Search couldn't reach 1 Forge.".to_owned(),
            "Try again",
            Action::RetrySearch,
        ),
        SearchProblem::Unreachable(count) => (
            format!("Search couldn't reach {count} Forges."),
            "Try again",
            Action::RetrySearch,
        ),
    };
    crate::ui::kit::ProblemNotice::new(
        "command-palette-search-problem",
        *theme,
        &crate::core::Problem::new(text),
    )
    .action(
        Button::text(
            "command-palette-search-action",
            *theme,
            ButtonTone::Neutral,
            label,
        )
        .size(ButtonSize::Sm)
        .on_activate(move |_| callback(action.clone()))
        .build(),
    )
    .build()
}

fn caption(theme: &ArtisanTheme, text: String) -> Element {
    TextRole::Caption
        .text(theme, text)
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .build()
}

fn guarded(
    session: u64,
    active: &Rc<Cell<bool>>,
    emit: Rc<dyn Fn(Event)>,
) -> impl Fn(Action) + 'static {
    let active = Rc::downgrade(active);
    move |action| {
        if active.upgrade().is_some_and(|active| active.get()) {
            emit(Event { session, action });
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/shell/palette/view.rs"]
mod tests;
