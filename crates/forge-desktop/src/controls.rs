use crate::frame::Size;
use artisan_api::desktop::{Button, FUNCTIONS, Input, PRINTABLE};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct Key(u16);

const MODIFIERS: [(u8, Key); 4] = [(2, Key(29)), (1, Key(42)), (4, Key(56)), (8, Key(125))];

impl Key {
    fn from_wire(code: u16) -> Result<Self, InputError> {
        let named = match code {
            36 => 28,
            48 => 15,
            51 => 14,
            53 => 1,
            115 => 102,
            116 => 104,
            117 => 111,
            119 => 107,
            121 => 109,
            123 => 105,
            124 => 106,
            125 => 108,
            126 => 103,
            _ => {
                if let Some(index) = FUNCTIONS.iter().position(|f| *f == code) {
                    let n = u16::try_from(index).expect("invariant: function keys fit in u16");
                    return Ok(Self(match n {
                        0..=9 => n + 59,
                        10..=11 => n + 77,
                        _ => n + 171,
                    }));
                }
                let ch = PRINTABLE
                    .as_bytes()
                    .get(usize::from(code))
                    .ok_or(InputError::UnknownKey)?;
                if *ch == b' ' {
                    return Ok(Self(57));
                }
                for (first, row) in [
                    (2, "1234567890-="),
                    (16, "qwertyuiop[]"),
                    (30, "asdfghjkl;'\u{60}"),
                    (43, "\\zxcvbnm,./"),
                ] {
                    if let Some(index) = row.as_bytes().iter().position(|c| c == ch) {
                        return Ok(Self(
                            first
                                + u16::try_from(index)
                                    .expect("invariant: keyboard row fits in u16"),
                        ));
                    }
                }
                return Err(InputError::UnknownKey);
            }
        };
        Ok(Self(named))
    }

    #[cfg(target_os = "linux")]
    pub(crate) const fn evdev(self) -> i32 {
        self.0 as i32
    }

    #[cfg(any(test, windows))]
    pub(crate) const fn scan(self) -> (u16, bool) {
        match self.0 {
            102 => (0x47, true),
            103 => (0x48, true),
            104 => (0x49, true),
            105 => (0x4b, true),
            106 => (0x4d, true),
            107 => (0x4f, true),
            108 => (0x50, true),
            109 => (0x51, true),
            111 => (0x53, true),
            125 => (0x5b, true),
            183..=190 => (self.0 - 183 + 0x64, false),
            code => (code, false),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum InputError {
    #[error("the viewer sent an unsupported key")]
    UnknownKey,
    #[error("the viewer sent unknown modifier flags")]
    Modifiers,
    #[error("the viewer sent an invalid text input event")]
    Text,
    #[error("the desktop update contains {count} input events")]
    Batch { count: usize },
}

pub(crate) enum Action {
    Move(u32, u32),
    Wheel(i32, i32),
    Button(Button, bool),
    Key(Key, bool),
    Text(String),
    Read,
    Write(String),
}

#[derive(Clone, Default)]
pub(crate) struct Controls {
    keys: BTreeMap<Key, u8>,
    flags: u8,
    buttons: Vec<Button>,
}

impl Controls {
    fn modifiers(&mut self, flags: u8, actions: &mut Vec<Action>) {
        for (mask, key) in MODIFIERS.into_iter().rev() {
            if self.flags & !flags & mask != 0 {
                actions.push(Action::Key(key, false));
            }
        }
        for (mask, key) in MODIFIERS {
            if flags & !self.flags & mask != 0 {
                actions.push(Action::Key(key, true));
            }
        }
        self.flags = flags;
    }

    pub(crate) fn release(&mut self) -> Vec<Action> {
        let mut actions = Vec::new();
        for key in self.keys.keys().rev() {
            actions.push(Action::Key(*key, false));
        }
        self.keys.clear();
        self.modifiers(0, &mut actions);
        for button in self.buttons.drain(..).rev() {
            actions.push(Action::Button(button, false));
        }
        actions
    }

    pub(crate) fn translate(
        &mut self,
        size: Size,
        events: Vec<Input>,
    ) -> Result<Vec<Action>, InputError> {
        if events.len() > 256 {
            return Err(InputError::Batch {
                count: events.len(),
            });
        }
        if events.is_empty() {
            return Ok(Vec::new());
        }
        let mut next = self.clone();
        let actions = next.apply(size, events)?;
        *self = next;
        Ok(actions)
    }

    fn apply(&mut self, size: Size, events: Vec<Input>) -> Result<Vec<Action>, InputError> {
        let (width, height) = size.dimensions();
        let point = |x: u32, y: u32| Action::Move(x.min(width - 1), y.min(height - 1));
        let mut actions = Vec::with_capacity(events.len());
        for event in events {
            match event {
                Input::Reset => actions.extend(self.release()),
                Input::ReadClipboard => actions.push(Action::Read),
                Input::WriteClipboard { text } => {
                    if text.contains('\0') || text.len() > 65_536 {
                        return Err(InputError::Text);
                    }
                    actions.push(Action::Write(text));
                }
                Input::Move { x, y } => actions.push(point(x, y)),
                Input::Wheel { x, y } => actions.push(Action::Wheel(x, y)),
                Input::Click { x, y, button, down } => {
                    actions.push(point(x, y));
                    if down && !self.buttons.contains(&button) {
                        self.buttons.push(button);
                        actions.push(Action::Button(button, true));
                    } else if !down && self.buttons.contains(&button) {
                        self.buttons.retain(|b| *b != button);
                        actions.push(Action::Button(button, false));
                    }
                }
                Input::Text { text } => {
                    if text.chars().any(char::is_control) {
                        return Err(InputError::Text);
                    }
                    self.modifiers(0, &mut actions);
                    actions.push(Action::Text(text));
                }
                Input::Key { code, flags, down } => {
                    if flags & !15 != 0 {
                        return Err(InputError::Modifiers);
                    }
                    let key = Key::from_wire(code)?;
                    if down {
                        self.modifiers(flags, &mut actions);
                        self.keys.insert(key, flags);
                        actions.push(Action::Key(key, true));
                    } else if self.keys.remove(&key).is_some() {
                        actions.push(Action::Key(key, false));
                        let held = self.keys.values().fold(0, |all, bits| all | bits);
                        self.modifiers(held & flags, &mut actions);
                    }
                }
            }
        }
        Ok(actions)
    }
}

#[cfg(test)]
#[path = "../tests/controls.rs"]
mod tests;
