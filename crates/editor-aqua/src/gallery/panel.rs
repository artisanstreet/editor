use super::inventory::{Coverage, Entry, Tab, Target, count, groups, of_tab};
use crate::ui::kit::{Button, ButtonSize, ButtonTone, HitArea, Space, Spaced, Surface, TextRole};
use crate::ui::menu_keys::{Direction, next_index};
use crate::ui::theme::ArtisanTheme;
use aqua_core::{InputEvent, Key, Modifiers, NamedKey};
use aqua_ui::element::{Container, Element, Scroll};
use aqua_ui::style::{Length, Style};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Hidden,
    Browsing,
    Search { skip_slash: bool },
}

#[derive(Debug)]
pub struct PanelState {
    pub(super) tab: Tab,
    pub(super) query: String,
    pub(super) catalog: Option<&'static str>,
    pub(super) selected: Option<&'static str>,
    pub(super) stage: Option<&'static str>,
    focus: Focus,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            tab: Tab::Views,
            query: String::new(),
            catalog: None,
            selected: None,
            stage: None,
            focus: Focus::Browsing,
        }
    }
}

impl PanelState {
    pub(super) fn activate(&mut self, entry: Entry) {
        self.selected = Some(entry.id);
        self.catalog = matches!(entry.target, Target::Component(_)).then_some(entry.id);
        self.stage = None;
        if matches!(entry.target, Target::ModelPicker | Target::ProjectPicker) {
            self.focus = Focus::Hidden;
        }
    }

    pub(super) fn hidden(&self) -> bool {
        self.focus == Focus::Hidden
    }

    fn searching(&self) -> bool {
        matches!(self.focus, Focus::Search { .. })
    }

    fn switch_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.selected = None;
        }
    }

    fn move_selection(&mut self, ui: &mut aqua::UiApp, direction: Direction) {
        let entries = of_tab(self.tab, &self.query);
        let at = self
            .selected
            .and_then(|id| entries.iter().position(|entry| entry.id == id));
        self.selected = next_index(at, entries.len(), direction).map(|i| entries[i].id);
        if let Some(id) = self.selected
            && let Some(node) = crate::shell::wheel::keyed_node(ui, &format!("gallery-entry-{id}"))
        {
            ui.tree_mut().scroll_into_view(node);
        }
    }

    fn edit(&mut self) -> &mut String {
        self.selected = None;
        &mut self.query
    }

    pub(super) fn intercept(
        &mut self,
        ui: &mut aqua::UiApp,
        input: &InputEvent,
        actions: &Actions,
    ) -> bool {
        if let InputEvent::TextInput { text } = input
            && self.searching()
        {
            let slash = matches!(self.focus, Focus::Search { skip_slash: true }) && text == "/";
            self.focus = Focus::Search { skip_slash: false };
            if !slash {
                self.edit().push_str(text);
            }
            return true;
        }
        let InputEvent::KeyDown(event) = input else {
            return false;
        };
        let alt = event.modifiers.contains(Modifiers::ALT);
        let cycle = alt && event.modifiers.contains(Modifiers::SHIFT);
        match event.key {
            Key::Char('g') if event.modifiers.contains(Modifiers::CONTROL) => {
                self.focus = if self.hidden() {
                    Focus::Browsing
                } else {
                    Focus::Hidden
                };
            }
            Key::Named(NamedKey::Escape) => {
                if self.catalog.is_some() || self.stage.is_some() {
                    self.catalog = None;
                    self.stage = None;
                } else {
                    self.focus = match self.focus {
                        Focus::Search { .. } => Focus::Browsing,
                        Focus::Browsing => Focus::Hidden,
                        Focus::Hidden => return false,
                    };
                }
            }
            Key::Named(NamedKey::Down) if alt => self.move_selection(ui, Direction::Forward),
            Key::Named(NamedKey::Up) if alt => self.move_selection(ui, Direction::Backward),
            Key::Named(NamedKey::Right) if cycle => self.switch_tab(super::next_tab(self.tab)),
            Key::Named(NamedKey::Left) if cycle => self.switch_tab(super::previous_tab(self.tab)),
            Key::Char('1') if alt => self.switch_tab(Tab::Views),
            Key::Char('2') if alt => self.switch_tab(Tab::Overlays),
            Key::Char('3') if alt => self.switch_tab(Tab::Components),
            Key::Named(NamedKey::Enter) if alt || self.searching() => {
                let target = if alt {
                    self.selected
                } else {
                    of_tab(self.tab, &self.query).first().map(|entry| entry.id)
                };
                if let Some(id) = target {
                    actions.borrow_mut().push_back(super::Pending::Entry(id));
                }
            }
            Key::Named(NamedKey::Backspace) if self.searching() => {
                self.edit().pop();
            }
            Key::Char('/') if self.focus == Focus::Browsing => {
                self.focus = Focus::Search { skip_slash: true };
            }
            Key::Named(_) | Key::Char(_) => return false,
        }
        true
    }
}

pub type SharedState = Rc<RefCell<PanelState>>;
pub type Actions = Rc<RefCell<VecDeque<super::Pending>>>;

pub(super) fn launcher(
    theme: &ArtisanTheme,
    state: &SharedState,
    dirty: &Rc<std::cell::Cell<bool>>,
) -> Element {
    let state = Rc::clone(state);
    let dirty = Rc::clone(dirty);
    Button::text("gallery-open", *theme, ButtonTone::Neutral, "Gallery")
        .size(ButtonSize::Sm)
        .on_activate(move |_| {
            state.borrow_mut().focus = Focus::Browsing;
            dirty.set(true);
        })
        .debug_selector("gallery-open")
        .build()
}

pub(crate) fn panel(
    theme: &ArtisanTheme,
    viewport_height: f32,
    state: &SharedState,
    actions: &Actions,
    dirty: &Rc<std::cell::Cell<bool>>,
) -> Element {
    let snapshot = state.borrow();
    let column = Container::column()
        .spaced(Space::S8)
        .style(Style::new().min_height(Length::Px(0.0)))
        .child(header(theme, state, dirty))
        .child(tabs(theme, state, dirty))
        .child(search(theme, &snapshot, state, dirty))
        .child(list(
            theme,
            &snapshot,
            state,
            actions,
            dirty,
            viewport_height,
        ))
        .child(footer(theme, &snapshot));
    floating(
        Surface::Menu
            .build(theme, vec![column.build()])
            .style(Style::new().min_height(Length::Px(0.0))),
    )
    .style(Style::new().width(Length::Px(360.0)))
}

fn floating(surface: Element) -> Element {
    Container::column()
        .padded(Space::S16)
        .style(
            Style::new()
                .absolute_at(None, None, Some(0.0), Some(0.0))
                .max_width(Length::Pct(100.0))
                .max_height(Length::Pct(100.0)),
        )
        .child(surface)
        .build()
        .debug_selector("gallery-panel")
}

fn header(theme: &ArtisanTheme, state: &SharedState, dirty: &Rc<std::cell::Cell<bool>>) -> Element {
    let state = Rc::clone(state);
    let dirty = Rc::clone(dirty);
    let hide = Button::text("gallery-hide", *theme, ButtonTone::Quiet, "Hide")
        .size(ButtonSize::Sm)
        .on_activate(move |_| {
            state.borrow_mut().focus = Focus::Hidden;
            dirty.set(true);
        })
        .build();
    Container::row()
        .style(Style::new().align(aqua_ui::AlignItems::CENTER))
        .child(
            Container::new()
                .style(Style::new().flex_grow(1.0))
                .child(
                    TextRole::Title
                        .text(theme, "Gallery")
                        .hsl_color(theme.colors.text.to_reference_text_color())
                        .build(),
                )
                .build(),
        )
        .child(hide)
        .build()
}

fn tabs(theme: &ArtisanTheme, state: &SharedState, dirty: &Rc<std::cell::Cell<bool>>) -> Element {
    let current = state.borrow().tab;
    let mut row = Container::row().spaced(Space::S4);
    for tab in Tab::ALL {
        let state = Rc::clone(state);
        let dirty = Rc::clone(dirty);
        let tone = if tab == current {
            ButtonTone::Neutral
        } else {
            ButtonTone::Quiet
        };
        row = row.child(
            Button::text(
                format!("gallery-tab-{}", tab.label()),
                *theme,
                tone,
                tab.label(),
            )
            .size(ButtonSize::Sm)
            .on_activate(move |_| {
                state.borrow_mut().switch_tab(tab);
                dirty.set(true);
            })
            .build(),
        );
    }
    row.build()
}

fn search(
    theme: &ArtisanTheme,
    snapshot: &PanelState,
    state: &SharedState,
    dirty: &Rc<std::cell::Cell<bool>>,
) -> Element {
    let state = Rc::clone(state);
    let dirty = Rc::clone(dirty);
    let shown = if snapshot.query.is_empty() {
        if snapshot.searching() {
            "Type to search".to_owned()
        } else {
            "Search".to_owned()
        }
    } else {
        format!(
            "{}{}",
            snapshot.query,
            if snapshot.searching() { "|" } else { "" }
        )
    };
    let ink = if snapshot.query.is_empty() {
        theme.colors.text_muted
    } else {
        theme.colors.text
    };
    let label = TextRole::Label
        .text(theme, shown)
        .wrap(false)
        .overflow(aqua_text::overflow::OverflowMode::StartEllipsis)
        .style(Style::new().min_width(Length::Px(0.0)))
        .hsl_color(ink.to_reference_text_color())
        .build();
    let focus = HitArea::new(
        "gallery-search",
        theme,
        aqua_core::Role::TextField,
        "Search the gallery",
    )
    .child(
        Container::new()
            .style(
                Style::new()
                    .align(aqua_ui::AlignItems::CENTER)
                    .height(Length::Px(ButtonSize::Sm.height()))
                    .min_width(Length::Px(0.0)),
            )
            .padded(Space::S8)
            .child(label)
            .build(),
    )
    .on_activate({
        let state = Rc::clone(&state);
        let dirty = Rc::clone(&dirty);
        move || {
            state.borrow_mut().focus = Focus::Search { skip_slash: false };
            dirty.set(true);
        }
    })
    .build();
    let clear = Button::text("gallery-search-clear", *theme, ButtonTone::Quiet, "Clear")
        .size(ButtonSize::Sm)
        .on_activate(move |_| {
            state.borrow_mut().edit().clear();
            dirty.set(true);
        })
        .build();
    let field = Surface::Field.build(theme, vec![focus]).style(
        Style::new()
            .flex_grow(1.0)
            .flex_basis(Length::Px(0.0))
            .min_width(Length::Px(0.0)),
    );
    Container::row()
        .spaced(Space::S4)
        .style(Style::new().align(aqua_ui::AlignItems::CENTER))
        .child(field)
        .child(clear)
        .build()
}

fn list_height(theme: &ArtisanTheme, viewport: f32) -> f32 {
    let row = ButtonSize::Sm.height();
    let gap = Space::S4.px();
    let field = Surface::Field.padding_px().mul_add(2.0, row);
    let header_and_tabs = row * 2.0;
    let edges = Space::S16.px() + Surface::Menu.padding_px();
    let gaps = Space::S8.px() * 4.0;
    let reserved = edges.mul_add(
        2.0,
        header_and_tabs + field + gaps + TextRole::Caption.line_px(theme),
    );
    let pitch = row + gap;
    let rows = ((viewport - reserved + gap) / pitch)
        .floor()
        .clamp(1.0, 10.0);
    rows.mul_add(pitch, -gap)
}

fn list(
    theme: &ArtisanTheme,
    snapshot: &PanelState,
    state: &SharedState,
    actions: &Actions,
    dirty: &Rc<std::cell::Cell<bool>>,
    viewport_height: f32,
) -> Element {
    let height = list_height(theme, viewport_height);
    let entries = of_tab(snapshot.tab, &snapshot.query);
    let mut content = Container::column().spaced(Space::S4);
    if entries.is_empty() {
        content = content.child(
            TextRole::Caption
                .text(theme, "Nothing matches this search.")
                .build(),
        );
    }
    for (group, items) in groups(&entries) {
        if height > ButtonSize::Sm.height() {
            content = content.child(
                Container::row()
                    .height(ButtonSize::Sm.height())
                    .style(Style::new().align(aqua_ui::AlignItems::CENTER))
                    .child(
                        TextRole::Caption
                            .text(theme, group)
                            .hsl_color(theme.colors.text_muted.to_reference_text_color())
                            .build(),
                    )
                    .build(),
            );
        }
        for entry in items {
            content = content.child(row(theme, &entry, snapshot, state, actions, dirty));
        }
    }
    Scroll::new()
        .preserve_offset(snapshot.selected.is_some())
        .style(
            Style::new()
                .axis(aqua_ui::style::Axis::Column)
                .min_height(Length::Px(0.0))
                .max_height(Length::Px(height)),
        )
        .child(content.style(Style::new().flex_shrink(0.0)).build())
        .build()
        .with_key("gallery-list")
}

fn row(
    theme: &ArtisanTheme,
    entry: &Entry,
    snapshot: &PanelState,
    state: &SharedState,
    actions: &Actions,
    dirty: &Rc<std::cell::Cell<bool>>,
) -> Element {
    let selected = snapshot.selected == Some(entry.id);
    let tone = if selected {
        ButtonTone::Neutral
    } else {
        ButtonTone::Quiet
    };
    let id = entry.id;
    let state = Rc::clone(state);
    let actions = Rc::clone(actions);
    let dirty = Rc::clone(dirty);
    let key = format!("gallery-entry-{id}");
    let button = Button::text(key.clone(), *theme, tone, entry.label)
        .size(ButtonSize::Sm)
        .on_activate(move |_| {
            state.borrow_mut().selected = Some(id);
            actions.borrow_mut().push_back(super::Pending::Entry(id));
            dirty.set(true);
        })
        .debug_selector(key)
        .build();
    Container::row().child(button).build()
}

fn footer(theme: &ArtisanTheme, snapshot: &PanelState) -> Element {
    let text = if snapshot.catalog.is_some() {
        "Browsing component catalog".to_owned()
    } else {
        format!(
            "{} · {} mounted · {} reachable · {} pending",
            snapshot.tab.label(),
            count(snapshot.tab, Coverage::Mounted),
            count(snapshot.tab, Coverage::Reachable),
            count(snapshot.tab, Coverage::Pending),
        )
    };
    TextRole::Caption
        .text(theme, text)
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .build()
}
