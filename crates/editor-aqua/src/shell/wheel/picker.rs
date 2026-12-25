use crate::composer::view::{PROJECT_ACTIONS, PROJECT_SCROLL};
use crate::ui::text::wheel_glide::WheelInput;
use aqua::UiApp;
use aqua_core::{InputEvent, NodeId, Point, PointerButton, PointerKind};

#[derive(Debug, Default)]
pub struct PickerPan(Option<Gesture>);

#[derive(Debug)]
struct Gesture {
    node: NodeId,
    contact: u64,
    position: Position,
}

#[derive(Debug)]
enum Position {
    Pressed(f32),
    Dragging(f32),
}

fn picker(ui: &UiApp, at: Point) -> Option<NodeId> {
    let tree = ui.tree();
    let projects = super::key_hash(PROJECT_SCROLL);
    let folders = super::key_hash(crate::sidebar::view::FOLDER_SCROLL);
    std::iter::successors(aqua_ui::events::hit_test(tree, at), |node| {
        tree.get(*node).and_then(|record| record.parent)
    })
    .find(|node| {
        tree.get(*node)
            .is_some_and(|record| record.key == Some(projects) || record.key == Some(folders))
    })
}

fn behind_actions(ui: &UiApp, at: Point) -> Option<NodeId> {
    let actions = super::keyed_node(ui, PROJECT_ACTIONS)?;
    if !super::under(ui, aqua_ui::events::hit_test(ui.tree(), at), actions) {
        return None;
    }
    super::keyed_node(ui, PROJECT_SCROLL)
}

fn scroll_by(ui: &mut UiApp, node: NodeId, delta: f32) -> bool {
    ui.tree().scroll_offset(node).is_some_and(|offset| {
        ui.tree_mut()
            .scroll_to(node, Point::new(offset.x, offset.y + delta))
    })
}

impl PickerPan {
    pub fn offer(&mut self, ui: &mut UiApp, input: &InputEvent) -> bool {
        match input {
            InputEvent::PointerDown(pointer, PointerButton::Primary)
                if pointer.kind == PointerKind::Touch =>
            {
                self.0 = picker(ui, pointer.position)
                    .or_else(|| behind_actions(ui, pointer.position))
                    .map(|node| Gesture {
                        node,
                        contact: pointer.contact,
                        position: Position::Pressed(pointer.position.y),
                    });
            }
            InputEvent::PointerMove(pointer) if pointer.kind == PointerKind::Touch => {
                if let Some(gesture) = self.0.as_mut().filter(|g| g.contact == pointer.contact) {
                    return gesture.drag(ui, pointer.position.y);
                }
            }
            InputEvent::PointerUp(pointer, _) => self.release(pointer.contact),
            InputEvent::PointerCancel { contact } => self.release(*contact),
            InputEvent::Focused(false) | InputEvent::PointerLeft => self.0 = None,
            InputEvent::Scroll { at, delta, .. } => {
                if let Some(node) = behind_actions(ui, *at)
                    && let Some(WheelInput::Notch(y) | WheelInput::Precise(y)) =
                        WheelInput::classify(*delta)
                {
                    return scroll_by(ui, node, y);
                }
            }
            InputEvent::PointerMove(_)
            | InputEvent::PointerDown(..)
            | InputEvent::Gesture { .. }
            | InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(true) => {}
        }
        false
    }

    fn release(&mut self, contact: u64) {
        if self
            .0
            .as_ref()
            .is_some_and(|gesture| gesture.contact == contact)
        {
            self.0 = None;
        }
    }
}

impl Gesture {
    fn drag(&mut self, ui: &mut UiApp, y: f32) -> bool {
        let last = match self.position {
            Position::Pressed(start) if (start - y).abs() <= 8.0 => return false,
            Position::Pressed(start) => {
                ui.tree_mut().take_press(self.contact);
                start
            }
            Position::Dragging(last) => last,
        };
        self.position = Position::Dragging(y);
        scroll_by(ui, self.node, last - y)
    }
}
