use aqua_core::{ImeEvent, InputEvent, Key, KeyEvent, Modifiers, NamedKey};
use artisan_api::desktop::{Chord, FUNCTIONS, Input, Keyboard, PRINTABLE};

pub(super) fn toggle(input: &InputEvent) -> bool {
    matches!(
        input,
        InputEvent::KeyDown(KeyEvent {
            key: Key::Char('d' | 'D'),
            modifiers,
            repeat: false,
        }) if *modifiers == Modifiers::CONTROL.union(Modifiers::SHIFT)
    )
}

fn mac_code(key: Key) -> Option<u16> {
    match key {
        Key::Char(c) => PRINTABLE
            .chars()
            .position(|k| k == c.to_ascii_lowercase() && k != '\0')
            .map(|n| u16::try_from(n).expect("invariant: Mac key table fits in u16")),
        Key::Named(k) => Some(match k {
            NamedKey::Enter => 36,
            NamedKey::Tab => 48,
            NamedKey::Backspace => 51,
            NamedKey::Escape => 53,
            NamedKey::Home => 115,
            NamedKey::End => 119,
            NamedKey::Delete => 117,
            NamedKey::PageUp => 116,
            NamedKey::PageDown => 121,
            NamedKey::Left => 123,
            NamedKey::Right => 124,
            NamedKey::Down => 125,
            NamedKey::Up => 126,
            NamedKey::Function(n) => *FUNCTIONS.get(usize::from(n.checked_sub(1)?))?,
            NamedKey::Insert | NamedKey::ContextMenu | NamedKey::Unidentified => return None,
        }),
    }
}

pub(super) fn translate(input: &InputEvent, keyboard: Keyboard) -> Option<Input> {
    match input {
        InputEvent::TextInput { text } | InputEvent::Ime(ImeEvent::Commit { text })
            if keyboard != Keyboard::Physical && !text.chars().any(char::is_control) =>
        {
            Some(Input::Text { text: text.clone() })
        }
        InputEvent::Focused(false) | InputEvent::PointerCancel { .. } => Some(Input::Reset),
        InputEvent::KeyDown(event) | InputEvent::KeyUp(event) => {
            let mods = event.modifiers;
            let mut flags = u8::from(mods.contains(Modifiers::SHIFT))
                | u8::from(mods.contains(Modifiers::CONTROL)) << 1
                | u8::from(mods.contains(Modifiers::ALT)) << 2
                | u8::from(mods.contains(Modifiers::LOGO)) << 3;
            if matches!(event.key, Key::Char(_))
                && keyboard != Keyboard::Physical
                && (flags & 0b1110 == 0 || flags & 0b0110 == 0b0110)
            {
                return None;
            }
            let mut code = mac_code(event.key)?;
            if keyboard == Keyboard::Familiar && matches!(code, 115 | 119) {
                code = if code == 115 { 123 } else { 124 };
                flags |= 8;
            }
            Some(Input::Key {
                code,
                flags,
                down: matches!(input, InputEvent::KeyDown(_)),
            })
        }
        InputEvent::PointerMove(_)
        | InputEvent::PointerDown(..)
        | InputEvent::PointerUp(..)
        | InputEvent::Gesture { .. }
        | InputEvent::PointerLeft
        | InputEvent::Scroll { .. }
        | InputEvent::ModifiersChanged(_)
        | InputEvent::TextInput { .. }
        | InputEvent::Ime(_)
        | InputEvent::ImeReplace { .. }
        | InputEvent::ImeSelect { .. }
        | InputEvent::Focused(true) => None,
    }
}

#[derive(Clone, Copy)]
pub(super) enum Clipboard {
    Fetch,
    Send,
}

pub(super) fn clipboard(input: &InputEvent) -> Option<Clipboard> {
    let InputEvent::KeyDown(key) = input else {
        return None;
    };
    if key.modifiers != Modifiers::CONTROL.union(Modifiers::SHIFT) {
        return None;
    }
    match key.key {
        Key::Char('c' | 'C') => Some(Clipboard::Fetch),
        Key::Char('v' | 'V') => Some(Clipboard::Send),
        Key::Char(_) | Key::Named(_) => None,
    }
}

pub(in crate::shell::root) fn shortcut(event: &InputEvent) -> Option<Chord> {
    let InputEvent::KeyDown(key) = event else {
        return None;
    };
    if key.repeat || toggle(event) || clipboard(event).is_some() {
        return None;
    }
    match translate(event, Keyboard::Native) {
        Some(Input::Key { code, flags, .. }) => Some(Chord { code, flags }),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Keys {
    held: std::collections::HashMap<Key, Chord>,
}

impl Keys {
    pub(super) fn clear(&mut self) {
        self.held.clear();
    }

    pub(super) fn action(
        &mut self,
        event: &InputEvent,
        keyboard: Keyboard,
        bindings: &[(Chord, Chord)],
    ) -> Option<Input> {
        match event {
            InputEvent::KeyDown(key) => {
                let Input::Key { code, flags, .. } = translate(event, keyboard)? else {
                    unreachable!("invariant: a translated key down has a key code")
                };
                let original = Chord { code, flags };
                let mapped = bindings
                    .iter()
                    .find(|(source, _)| *source == original)
                    .map_or(original, |(_, dest)| *dest);
                let held = self.held.entry(key.key).or_insert(mapped);
                Some(Input::Key {
                    code: held.code,
                    flags: held.flags,
                    down: true,
                })
            }
            InputEvent::KeyUp(key) => {
                let held = self.held.remove(&key.key)?;
                Some(Input::Key {
                    code: held.code,
                    flags: held.flags,
                    down: false,
                })
            }
            InputEvent::Focused(false) | InputEvent::PointerCancel { .. } => {
                self.clear();
                Some(Input::Reset)
            }
            InputEvent::PointerMove(_)
            | InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::Gesture { .. }
            | InputEvent::PointerLeft
            | InputEvent::Scroll { .. }
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(true) => translate(event, keyboard),
        }
    }
}
