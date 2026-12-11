use super::inventory::{Coverage, Entry, Tab, count, groups, of_tab};
use crate::ui::kit::{Button, ButtonSize, ButtonTone, HitArea, Space, Spaced, Surface, TextRole};
use crate::ui::theme::ArtisanTheme;
use aqua_ui::element::{Container, Element, Scroll};
use aqua_ui::style::{Length, Style};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

#[derive(Debug)]
pub struct PanelState {
    pub(crate) tab: Tab,
    pub(crate) query: String,
    pub(crate) search_focused: bool,
    pub(crate) collapsed: bool,
    pub(crate) catalog: Option<&'static str>,
    pub(crate) selected: Option<&'static str>,
    pub(crate) stage: Option<&'static str>,
    pub(crate) swallow_text: bool,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            tab: Tab::Views,
            query: String::new(),
            search_focused: false,
            collapsed: false,
            catalog: None,
            selected: None,
            stage: None,
            swallow_text: false,
        }
    }
}

pub type SharedState = Rc<RefCell<PanelState>>;
pub type Actions = Rc<RefCell<VecDeque<super::Pending>>>;

pub(crate) fn panel(
    theme: &ArtisanTheme,
    state: &SharedState,
    actions: &Actions,
    dirty: &Rc<std::cell::Cell<bool>>,
) -> Element {
    let snapshot = state.borrow();
    if snapshot.collapsed {
        let state = Rc::clone(state);
        let dirty = Rc::clone(dirty);
        let pill = Button::text("gallery-open", *theme, ButtonTone::Neutral, "Gallery")
            .size(ButtonSize::Sm)
            .on_activate(move |_| {
                state.borrow_mut().collapsed = false;
                dirty.set(true);
            })
            .debug_selector("gallery-open")
            .build();
        return floating(Surface::Pill(36.0).build(theme, vec![pill]), 16.0, 16.0);
    }
    let mut column = Container::column().spaced(Space::S8);
    column = column.child(header(theme, state, dirty));
    column = column.child(tabs(theme, state, dirty));
    column = column.child(search(theme, &snapshot, state, dirty));
    column = column.child(list(theme, &snapshot, state, actions, dirty));
    column = column.child(footer(theme, &snapshot));
    drop(snapshot);
    floating(Surface::Menu.build(theme, vec![column.build()]), 16.0, 16.0)
        .style(Style::new().width(Length::Px(360.0)))
}

fn floating(surface: Element, right: f32, bottom: f32) -> Element {
    Container::new()
        .style(
            Style::new()
                .absolute_at(None, None, Some(right), Some(bottom))
                .width(Length::Auto),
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
            state.borrow_mut().collapsed = true;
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
                state.borrow_mut().tab = tab;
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
        if snapshot.search_focused {
            "Type to search".to_owned()
        } else {
            "Search".to_owned()
        }
    } else {
        format!(
            "{}{}",
            snapshot.query,
            if snapshot.search_focused { "|" } else { "" }
        )
    };
    let ink = if snapshot.query.is_empty() {
        theme.colors.text_muted
    } else {
        theme.colors.text
    };
    let label = TextRole::Label
        .text(theme, shown)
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
                    .height(Length::Px(28.0)),
            )
            .padded(Space::S8)
            .child(label)
            .build(),
    )
    .on_activate({
        let state = Rc::clone(&state);
        let dirty = Rc::clone(&dirty);
        move || {
            state.borrow_mut().search_focused = true;
            dirty.set(true);
        }
    })
    .build();
    let clear = Button::text("gallery-search-clear", *theme, ButtonTone::Quiet, "Clear")
        .size(ButtonSize::Sm)
        .on_activate(move |_| {
            state.borrow_mut().query.clear();
            dirty.set(true);
        })
        .build();
    let field = Surface::Field.build(
        theme,
        vec![
            Container::new()
                .style(Style::new().width(Length::Px(248.0)))
                .child(focus)
                .build(),
        ],
    );
    Container::row()
        .spaced(Space::S4)
        .style(Style::new().align(aqua_ui::AlignItems::CENTER))
        .child(field)
        .child(clear)
        .build()
}

fn list(
    theme: &ArtisanTheme,
    snapshot: &PanelState,
    state: &SharedState,
    actions: &Actions,
    dirty: &Rc<std::cell::Cell<bool>>,
) -> Element {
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
        content = content.child(
            TextRole::Caption
                .text(theme, group)
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .build(),
        );
        for entry in items {
            content = content.child(row(theme, &entry, snapshot, state, actions, dirty));
        }
    }
    Scroll::new()
        .style(
            Style::new()
                .axis(aqua_ui::style::Axis::Column)
                .max_height(Length::Px(340.0)),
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
    let button = Button::text(format!("gallery-entry-{id}"), *theme, tone, entry.label)
        .size(ButtonSize::Sm)
        .on_activate(move |_| {
            state.borrow_mut().selected = Some(id);
            actions.borrow_mut().push_back(super::Pending::Entry(id));
            dirty.set(true);
        })
        .debug_selector(format!("gallery-entry-{id}"))
        .build();
    Container::column()
        .style(Style::new().width(Length::Pct(100.0)))
        .child(
            Container::row()
                .style(
                    Style::new()
                        .width(Length::Pct(100.0))
                        .align(aqua_ui::AlignItems::CENTER),
                )
                .child(button)
                .build(),
        )
        .build()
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
