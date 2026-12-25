use artisan_api::desktop::shared::{
    At, Button, ButtonChange, Event, KeyChange, Modifiers, Pen, Phase, PhysicalKey, TypedText,
    Wheel,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Key {
        key: PhysicalKey,
        change: KeyChange,
    },
    Text(TypedText),
    Move {
        at: At,
    },
    MoveBy {
        x: i32,
        y: i32,
    },
    Button {
        at: At,
        button: Button,
        change: ButtonChange,
    },
    Wheel {
        at: At,
        by: Wheel,
    },
    Touch {
        contact: u8,
        at: At,
        phase: Phase,
    },
    Pen {
        at: At,
        phase: Phase,
        pen: Pen,
    },
}

#[derive(Debug, Default)]
pub(super) struct Held {
    keys: Vec<PhysicalKey>,
    implied: Vec<PhysicalKey>,
    buttons: BTreeMap<Button, At>,
    contacts: BTreeMap<u8, At>,
    pen: Option<(At, Pen)>,
}

pub(super) enum Step {
    Act(Action),
    SecureAttention,
}

const fn key(key: PhysicalKey, change: KeyChange) -> Step {
    Step::Act(Action::Key { key, change })
}

impl Held {
    pub(super) fn is_empty(&self) -> bool {
        self.keys.is_empty()
            && self.implied.is_empty()
            && self.buttons.is_empty()
            && self.contacts.is_empty()
            && self.pen.is_none()
    }

    pub(super) fn release(&mut self) -> Vec<Action> {
        let buttons = std::mem::take(&mut self.buttons)
            .into_iter()
            .map(|(button, at)| Action::Button {
                at,
                button,
                change: ButtonChange::Up,
            });
        let contacts = std::mem::take(&mut self.contacts)
            .into_iter()
            .map(|(contact, at)| Action::Touch {
                contact,
                at,
                phase: Phase::Cancel,
            });
        let pen = self.pen.take().map(|(at, pen)| Action::Pen {
            at,
            phase: Phase::Cancel,
            pen,
        });
        let keys = std::mem::take(&mut self.keys)
            .into_iter()
            .rev()
            .chain(std::mem::take(&mut self.implied).into_iter().rev())
            .map(|key| Action::Key {
                key,
                change: KeyChange::Up,
            });
        buttons.chain(contacts).chain(pen).chain(keys).collect()
    }

    fn imply(&mut self, modifiers: Modifiers, steps: &mut Vec<Step>) {
        let wanted: Vec<PhysicalKey> = modifiers
            .keys()
            .filter(|wanted| {
                !self
                    .keys
                    .iter()
                    .any(|held| held == wanted || held.usage() == wanted.usage() + 4)
            })
            .collect();
        for stale in self
            .implied
            .extract_if(.., |held| !wanted.contains(held))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            steps.push(key(stale, KeyChange::Up));
        }
        for modifier in wanted {
            if !self.implied.contains(&modifier) {
                self.implied.push(modifier);
                steps.push(key(modifier, KeyChange::Down));
            }
        }
    }

    pub(super) fn follow(&mut self, event: Event) -> Vec<Step> {
        let mut steps = Vec::new();
        match event {
            Event::ReleaseAll => steps.extend(self.release().into_iter().map(Step::Act)),
            Event::SecureAttention => {
                steps.extend(self.release().into_iter().map(Step::Act));
                steps.push(Step::SecureAttention);
            }
            Event::Text(text) => {
                self.imply(Modifiers::NONE, &mut steps);
                steps.push(Step::Act(Action::Text(text)));
            }
            Event::Key {
                key: pressed,
                change,
                modifiers,
            } => self.press(pressed, change, modifiers, &mut steps),
            Event::Move { at } => {
                self.drag(at);
                steps.push(Step::Act(Action::Move { at }));
            }
            Event::MoveBy { x, y } => steps.push(Step::Act(Action::MoveBy { x, y })),
            Event::Button {
                at,
                button,
                change,
                modifiers,
            } => {
                let known = match change {
                    ButtonChange::Down { .. } => self.buttons.insert(button, at).is_none(),
                    ButtonChange::Up => self.buttons.remove(&button).is_some(),
                };
                if known {
                    self.imply(modifiers, &mut steps);
                    steps.push(Step::Act(Action::Button { at, button, change }));
                }
            }
            Event::Wheel { at, by, modifiers } => {
                self.imply(modifiers, &mut steps);
                steps.push(Step::Act(Action::Wheel { at, by }));
            }
            Event::Touch { contact, at, phase } => {
                let known = match phase {
                    Phase::Down => self.contacts.insert(contact, at).is_none(),
                    Phase::Move => self.contacts.get_mut(&contact).is_some_and(|held| {
                        *held = at;
                        true
                    }),
                    Phase::Up | Phase::Cancel => self.contacts.remove(&contact).is_some(),
                    Phase::Hover => false,
                };
                if known {
                    steps.push(Step::Act(Action::Touch { contact, at, phase }));
                }
            }
            Event::Pen { at, phase, pen } => {
                self.pen = match phase {
                    Phase::Hover | Phase::Down | Phase::Move => Some((at, pen)),
                    Phase::Up | Phase::Cancel => None,
                };
                steps.push(Step::Act(Action::Pen { at, phase, pen }));
            }
        }
        steps
    }

    fn drag(&mut self, at: At) {
        for held in self.buttons.values_mut() {
            *held = at;
        }
    }

    fn press(
        &mut self,
        pressed: PhysicalKey,
        change: KeyChange,
        modifiers: Modifiers,
        steps: &mut Vec<Step>,
    ) {
        let held = self.keys.contains(&pressed);
        match change {
            KeyChange::Down | KeyChange::Repeat => {
                if (0xe0..=0xe7).contains(&pressed.usage()) {
                    if let Some(index) = self.implied.iter().position(|key| *key == pressed) {
                        self.implied.remove(index);
                        self.keys.push(pressed);
                        return;
                    }
                } else {
                    self.imply(modifiers, steps);
                }
                if held {
                    steps.push(key(pressed, KeyChange::Repeat));
                } else {
                    self.keys.push(pressed);
                    steps.push(key(pressed, KeyChange::Down));
                }
            }
            KeyChange::Up => {
                if held {
                    self.keys.retain(|key| *key != pressed);
                    steps.push(key(pressed, KeyChange::Up));
                }
                let typing = self
                    .keys
                    .iter()
                    .any(|key| !(0xe0..=0xe7).contains(&key.usage()));
                if !typing {
                    self.imply(Modifiers::NONE, steps);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/shared/held.rs"]
mod tests;
