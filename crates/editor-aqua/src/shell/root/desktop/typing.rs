use super::keys::{named_usage, plain_usage, tap, typed};
use crate::ui::text::{Mode, editor::Editor};
use aqua_core::NamedKey;
use artisan_api::desktop::shared::{Event, Modifiers};
use std::{cell::RefCell, rc::Rc};

const PADDING: &str = "        ";
const FULL: usize = 160;
const BACKSPACE: u16 = 0x2a;
const DELETE: u16 = 0x4c;

pub(super) struct Typing {
    pub(super) field: Rc<RefCell<Editor>>,
    pub(super) sticky: Modifiers,
    shown: String,
}

impl Typing {
    pub(super) fn new() -> Self {
        let mut field = Editor::new(PADDING, Mode::SingleLine);
        field.set_text(PADDING);
        Self {
            field: Rc::new(RefCell::new(field)),
            sticky: Modifiers::NONE,
            shown: PADDING.to_owned(),
        }
    }

    pub(super) fn toggle(&mut self, modifier: Modifiers) {
        let kept = u8::from(self.sticky) ^ u8::from(modifier);
        self.sticky =
            Modifiers::try_from(kept).expect("invariant: toggled modifiers stay known modifiers");
    }

    pub(super) fn spend(&mut self) -> Modifiers {
        std::mem::replace(&mut self.sticky, Modifiers::NONE)
    }

    pub(super) fn press(&mut self, usage: u16) -> Vec<Event> {
        tap(usage, self.spend()).into()
    }

    pub(super) fn named(&mut self, named: NamedKey) -> Vec<Event> {
        let usage = named_usage(named).filter(|usage| !matches!(*usage, BACKSPACE | DELETE));
        usage.map_or_else(Vec::new, |usage| self.press(usage))
    }

    pub(super) fn changed(&mut self) -> Vec<Event> {
        let now = self.field.borrow().text().to_owned();
        let (erased, added) = difference(&self.shown, &now);
        let mut events = (0..erased)
            .flat_map(|_| tap(BACKSPACE, Modifiers::NONE))
            .collect::<Vec<_>>();
        events.extend(self.letters(added));
        let settled = now.len() < PADDING.len() || now.len() > FULL;
        self.shown = if settled {
            self.field.borrow_mut().set_text(PADDING);
            PADDING.to_owned()
        } else {
            now
        };
        events
    }

    fn letters(&mut self, added: &str) -> Vec<Event> {
        let mut letters = added.chars();
        if self.sticky != Modifiers::NONE
            && let (Some(letter), None) = (letters.next(), letters.next())
            && let Some(usage) = plain_usage(letter)
        {
            return self.press(usage);
        }
        if added.is_empty() {
            return Vec::new();
        }
        self.sticky = Modifiers::NONE;
        typed(added)
    }
}

fn difference<'a>(before: &str, after: &'a str) -> (usize, &'a str) {
    let shared: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(letter, _)| letter.len_utf8())
        .sum();
    let (_, erased) = before.split_at(shared);
    let (_, added) = after.split_at(shared);
    (erased.chars().count(), added)
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/typing.rs"]
mod tests;
