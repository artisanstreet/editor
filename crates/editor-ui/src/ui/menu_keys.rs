use aqua::UiApp;
use aqua_core::{InputEvent, Key, NamedKey, NodeId, Role};
use aqua_ui::element::Element;

pub const POPOVER_MENU: &str = "popover-menu";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Forward,
    Backward,
}

#[must_use]
pub const fn next_index(at: Option<usize>, count: usize, direction: Direction) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match (at, direction) {
        (None, Direction::Forward) => 0,
        (None, Direction::Backward) => count - 1,
        (Some(index), Direction::Forward) => (index + 1) % count,
        (Some(index), Direction::Backward) => (index + count - 1) % count,
    })
}

#[must_use]
pub fn dismiss_on_tab(element: Element, dismiss: impl Fn() + 'static) -> Element {
    use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
    element.on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
        if matches!(
            &event.input,
            RoutedInput::Native(InputEvent::KeyDown(key)) if key.key == Key::Named(NamedKey::Tab)
        ) {
            dismiss();
            InputResponse {
                stop_propagation: true,
                ..InputResponse::handled()
            }
        } else {
            InputResponse::default()
        }
    })
}

#[must_use]
pub fn trigger(element: Element, expanded: bool, on_open: impl Fn() + 'static) -> Element {
    use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
    element
        .aria_expanded(expanded)
        .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
            if !expanded
                && matches!(
                    &event.input,
                    RoutedInput::Native(InputEvent::KeyDown(key))
                        if key.modifiers.is_empty()
                            && matches!(key.key, Key::Named(NamedKey::Down | NamedKey::Up))
                )
            {
                on_open();
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            } else {
                InputResponse::default()
            }
        })
}

fn is_menu(ui: &UiApp, node: NodeId) -> bool {
    ui.tree().get(node).is_some_and(|record| {
        record.debug_selector.as_deref() == Some(POPOVER_MENU)
            || record.semantics.role == Role::Menu
    })
}

fn is_popover_menu(ui: &UiApp, node: NodeId) -> bool {
    ui.tree()
        .get(node)
        .is_some_and(|record| record.debug_selector.as_deref() == Some(POPOVER_MENU))
}

fn is_menu_item(ui: &UiApp, node: NodeId) -> bool {
    ui.tree()
        .get(node)
        .is_some_and(|record| record.semantics.role == Role::MenuItem)
}

fn menu_of(ui: &UiApp, focused: NodeId) -> Option<NodeId> {
    let mut node = focused;
    loop {
        if is_menu(ui, node) {
            return Some(node);
        }
        node = ui.tree().get(node)?.parent?;
    }
}

fn menu_below(ui: &UiApp, root: NodeId) -> Option<NodeId> {
    ui.tree()
        .traverse()
        .into_iter()
        .find(|node| is_menu(ui, *node) && within(ui, *node, root))
}

#[must_use]
pub fn within(ui: &UiApp, mut node: NodeId, menu: NodeId) -> bool {
    loop {
        if node == menu {
            return true;
        }
        match ui.tree().get(node).and_then(|record| record.parent) {
            Some(parent) => node = parent,
            None => return false,
        }
    }
}

enum Move {
    Step(Direction),
    First,
    Last,
}

pub fn cycle(ui: &mut UiApp, input: &InputEvent) -> bool {
    let InputEvent::KeyDown(key) = input else {
        return false;
    };
    if !key.modifiers.is_empty() {
        return false;
    }
    let movement = match key.key {
        Key::Named(NamedKey::Down) => Move::Step(Direction::Forward),
        Key::Named(NamedKey::Up) => Move::Step(Direction::Backward),
        Key::Named(NamedKey::Home) => Move::First,
        Key::Named(NamedKey::End) => Move::Last,
        Key::Char(_) | Key::Named(_) => return false,
    };
    let Some(focused) = ui.tree().focused() else {
        return false;
    };
    let Some(menu) = menu_of(ui, focused).or_else(|| menu_below(ui, focused)) else {
        return false;
    };
    let descendants: Vec<_> = aqua_ui::events::focusable_nodes(ui.tree())
        .into_iter()
        .filter(|node| *node != menu && within(ui, *node, menu))
        .collect();
    let menu_items: Vec<_> = descendants
        .iter()
        .copied()
        .filter(|node| is_menu_item(ui, *node))
        .collect();
    let items = if !menu_items.is_empty() || !is_popover_menu(ui, menu) {
        menu_items
    } else {
        descendants
    };
    let next = match movement {
        Move::Step(direction) => {
            let at = items.iter().position(|node| *node == focused);
            next_index(at, items.len(), direction)
        }
        Move::First => (!items.is_empty()).then_some(0),
        Move::Last => items.len().checked_sub(1),
    };
    let Some(next) = next else {
        return false;
    };
    ui.tree().queue_interaction_input(input);
    ui.tree_mut().set_focused(Some(items[next]));
    ui.tree_mut().scroll_into_view(items[next]);
    true
}
