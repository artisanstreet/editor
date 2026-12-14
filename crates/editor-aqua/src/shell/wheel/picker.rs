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
    let projects = super::key_hash(crate::composer::view::PROJECT_SCROLL);
    let folders = super::key_hash(crate::sidebar::view::FOLDER_SCROLL);
    std::iter::successors(aqua_ui::events::hit_test(tree, at), |node| {
        tree.get(*node).and_then(|record| record.parent)
    })
    .find(|node| {
        tree.get(*node)
            .is_some_and(|record| record.key == Some(projects) || record.key == Some(folders))
    })
}

impl PickerPan {
    pub fn offer(&mut self, ui: &mut UiApp, input: &InputEvent) -> bool {
        match input {
            InputEvent::PointerDown(pointer, PointerButton::Primary)
                if pointer.kind == PointerKind::Touch =>
            {
                self.0 = picker(ui, pointer.position).map(|node| Gesture {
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
            InputEvent::Focused(false) => self.0 = None,
            InputEvent::PointerMove(_)
            | InputEvent::PointerDown(..)
            | InputEvent::Scroll { .. }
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
            Position::Pressed(last) | Position::Dragging(last) => last,
        };
        self.position = Position::Dragging(y);
        ui.tree().scroll_offset(self.node).is_some_and(|offset| {
            ui.tree_mut()
                .scroll_to(self.node, Point::new(offset.x, offset.y + (last - y)))
        })
    }
}
