use aqua_core::{
    HardwareKey, ImeEvent, InputEvent, Key, KeyChange as HardwareChange, KeyEvent, NamedKey,
};
use artisan_api::desktop::{
    Chord, FUNCTIONS, LayoutKeys, PRINTABLE,
    shared::{Event, KeyChange, Modifiers, PhysicalKey, TypedText},
};
use std::collections::{BTreeMap, BTreeSet};

const CONTROL_LEFT: u16 = 0xe0;
const ALT_LEFT: u16 = 0xe2;
const ALT_RIGHT: u16 = 0xe6;
const TAB: u16 = 0x2b;
const HOME: u16 = 0x4a;
const END: u16 = 0x4d;
const LEFT: u16 = 0x50;
const RIGHT: u16 = 0x4f;
const UP: u16 = 0x52;
const DOWN: u16 = 0x51;
const KEY_C: u16 = 0x06;
const KEY_D: u16 = 0x07;
const KEY_V: u16 = 0x19;
const KEY_X: u16 = 0x1b;
const INSERT: u16 = 0x49;

const PLAIN: &str = "abcdefghijklmnopqrstuvwxyz1234567890\n\u{1b}\u{8}\t -=[]\\\0;'`,./";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Convention {
    Apple,
    Other,
}

impl Convention {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) const fn here() -> Self {
        if cfg!(target_vendor = "apple") {
            Self::Apple
        } else {
            Self::Other
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn here() -> Self {
        let agent = web_sys::window()
            .expect("invariant: the browser Editor runs in a window")
            .navigator()
            .user_agent();
        match agent {
            Ok(agent)
                if ["Mac", "iPhone", "iPad"]
                    .iter()
                    .any(|name| agent.contains(name)) =>
            {
                Self::Apple
            }
            Ok(_) => Self::Other,
            Err(error) => {
                tracing::warn!(?error, "read which system the browser runs on");
                Self::Other
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Physical,
    Native,
    Familiar { here: Convention, there: Convention },
    MappedByHost,
    Custom(Vec<(Chord, Chord)>),
}

impl Style {
    pub(super) fn of(
        keyboard: LayoutKeys,
        bindings: &[(Chord, Chord)],
        here: Convention,
        there: Convention,
    ) -> Self {
        match keyboard {
            LayoutKeys::Physical => Self::Physical,
            LayoutKeys::Native => Self::Native,
            LayoutKeys::Familiar if here == there => Self::Native,
            LayoutKeys::Familiar => Self::Familiar { here, there },
            LayoutKeys::Custom => Self::Custom(bindings.to_vec()),
        }
    }

    fn forwards(&self, usage: u16, here: Convention) -> bool {
        match self {
            Self::Physical => true,
            Self::Native => match usage & !4 {
                0xe1 => false,
                ALT_LEFT => here == Convention::Other && usage == ALT_LEFT,
                _ => true,
            },
            Self::Familiar { .. } | Self::MappedByHost | Self::Custom(_) => false,
        }
    }

    fn translate(&self, usage: u16, modifiers: Modifiers) -> (u16, Modifiers) {
        match self {
            Self::Physical | Self::Native => (usage, modifiers),
            Self::MappedByHost => match usage {
                HOME => (LEFT, modifiers.with(Modifiers::META)),
                END => (RIGHT, modifiers.with(Modifiers::META)),
                _ => (usage, modifiers),
            },
            Self::Familiar {
                here: Convention::Other,
                there: Convention::Apple,
            } => to_apple(usage, modifiers),
            Self::Familiar { .. } => from_apple(usage, modifiers),
            Self::Custom(bindings) => bindings
                .iter()
                .find(|(source, _)| {
                    source.flags == u8::from(modifiers)
                        && editor_core::desktop::physical(source.code)
                            .is_some_and(|key| key.usage() == usage)
                })
                .and_then(|(_, target)| {
                    Some((
                        editor_core::desktop::physical(target.code)?.usage(),
                        Modifiers::try_from(target.flags)
                            .expect("invariant: a recorded shortcut has known modifiers"),
                    ))
                })
                .unwrap_or((usage, modifiers)),
        }
    }
}

fn swapped(modifiers: Modifiers, pairs: &[(Modifiers, Modifiers)]) -> Modifiers {
    [
        Modifiers::SHIFT,
        Modifiers::CONTROL,
        Modifiers::ALT,
        Modifiers::META,
    ]
    .into_iter()
    .filter(|modifier| modifiers.has(*modifier))
    .map(|modifier| {
        pairs
            .iter()
            .find(|(from, _)| *from == modifier)
            .map_or(modifier, |(_, to)| *to)
    })
    .fold(Modifiers::NONE, Modifiers::with)
}

fn to_apple(usage: u16, modifiers: Modifiers) -> (u16, Modifiers) {
    let swap = |modifiers| {
        swapped(
            modifiers,
            &[
                (Modifiers::CONTROL, Modifiers::META),
                (Modifiers::META, Modifiers::CONTROL),
            ],
        )
    };
    let control = modifiers.has(Modifiers::CONTROL);
    match usage {
        TAB => (
            usage,
            swapped(modifiers, &[(Modifiers::ALT, Modifiers::META)]),
        ),
        HOME | END => {
            let to = match (usage == HOME, control) {
                (true, false) => LEFT,
                (false, false) => RIGHT,
                (true, true) => UP,
                (false, true) => DOWN,
            };
            (to, swap(modifiers).with(Modifiers::META))
        }
        LEFT | RIGHT if control => (
            usage,
            swapped(modifiers, &[(Modifiers::CONTROL, Modifiers::ALT)]),
        ),
        _ => (usage, swap(modifiers)),
    }
}

fn from_apple(usage: u16, modifiers: Modifiers) -> (u16, Modifiers) {
    let command = modifiers.has(Modifiers::META);
    let without = |gone: Modifiers| swapped(modifiers, &[(gone, Modifiers::NONE)]);
    match usage {
        TAB => (
            usage,
            swapped(modifiers, &[(Modifiers::META, Modifiers::ALT)]),
        ),
        LEFT if command => (HOME, without(Modifiers::META)),
        RIGHT if command => (END, without(Modifiers::META)),
        LEFT | RIGHT if modifiers.has(Modifiers::ALT) => (
            usage,
            swapped(modifiers, &[(Modifiers::ALT, Modifiers::CONTROL)]),
        ),
        _ => (
            usage,
            swapped(modifiers, &[(Modifiers::META, Modifiers::CONTROL)]),
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Down {
    Withheld,
    Sent {
        key: PhysicalKey,
        modifiers: Modifiers,
    },
}

#[derive(Debug)]
pub(super) struct Keys {
    here: Convention,
    down: BTreeMap<u16, Down>,
    pressed: Option<u16>,
    layout: BTreeMap<u16, u16>,
    hardware: BTreeSet<u16>,
    logical: BTreeSet<u16>,
}

const fn is_modifier(usage: u16) -> bool {
    matches!(usage, 0xe0..=0xe7)
}

const fn is_printable(usage: u16) -> bool {
    matches!(usage, 0x04..=0x27 | 0x2c..=0x38 | 0x54..=0x57 | 0x59..=0x64 | 0x85..=0x89)
}

const fn is_keypad_digit(usage: u16) -> bool {
    matches!(usage, 0x59..=0x63)
}

fn physical(usage: u16) -> PhysicalKey {
    PhysicalKey::try_from(usage).expect("invariant: known keyboard usages are physical keys")
}

const fn key(key: PhysicalKey, change: KeyChange, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        change,
        modifiers,
    }
}

pub(super) fn plain_usage(letter: char) -> Option<u16> {
    let index = PLAIN
        .chars()
        .position(|known| known != '\0' && known == letter.to_ascii_lowercase())?;
    Some(4 + u16::try_from(index).expect("invariant: the plain key table is short"))
}

pub(super) const fn named_usage(named: NamedKey) -> Option<u16> {
    Some(match named {
        NamedKey::Enter => 0x28,
        NamedKey::Escape => 0x29,
        NamedKey::Backspace => 0x2a,
        NamedKey::Tab => TAB,
        NamedKey::Insert => INSERT,
        NamedKey::Home => HOME,
        NamedKey::PageUp => 0x4b,
        NamedKey::Delete => 0x4c,
        NamedKey::End => END,
        NamedKey::PageDown => 0x4e,
        NamedKey::Right => RIGHT,
        NamedKey::Left => LEFT,
        NamedKey::Down => DOWN,
        NamedKey::Up => UP,
        NamedKey::ContextMenu => 0x65,
        NamedKey::Function(number @ 1..=12) => 0x39 + number as u16,
        NamedKey::Function(number @ 13..=24) => 0x5b + number as u16,
        NamedKey::Function(_) | NamedKey::Unidentified => return None,
    })
}

pub(super) fn tap(usage: u16, modifiers: Modifiers) -> [Event; 2] {
    let pressed = physical(usage);
    [
        key(pressed, KeyChange::Down, modifiers),
        key(pressed, KeyChange::Up, modifiers),
    ]
}

pub(super) fn carried(modifiers: aqua_core::Modifiers) -> Modifiers {
    [
        (aqua_core::Modifiers::SHIFT, Modifiers::SHIFT),
        (aqua_core::Modifiers::CONTROL, Modifiers::CONTROL),
        (aqua_core::Modifiers::ALT, Modifiers::ALT),
        (aqua_core::Modifiers::LOGO, Modifiers::META),
    ]
    .into_iter()
    .filter(|(held, _)| modifiers.contains(*held))
    .map(|(_, modifier)| modifier)
    .fold(Modifiers::NONE, Modifiers::with)
}

impl Keys {
    pub(super) const fn new(here: Convention) -> Self {
        Self {
            here,
            down: BTreeMap::new(),
            pressed: None,
            layout: BTreeMap::new(),
            hardware: BTreeSet::new(),
            logical: BTreeSet::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.down.clear();
        self.pressed = None;
        self.hardware.clear();
        self.logical.clear();
    }

    fn holds(&self, usage: u16) -> bool {
        self.down.contains_key(&usage)
    }

    pub(super) fn modifiers(&self) -> Modifiers {
        [
            (0xe0, Modifiers::CONTROL),
            (0xe1, Modifiers::SHIFT),
            (0xe2, Modifiers::ALT),
            (0xe3, Modifiers::META),
        ]
        .into_iter()
        .filter(|(left, _)| self.holds(*left) || self.holds(left + 4))
        .map(|(_, modifier)| modifier)
        .fold(Modifiers::NONE, Modifiers::with)
    }

    pub(super) fn on_pointer(&self, style: &Style) -> Modifiers {
        style.translate(0, self.modifiers()).1
    }

    fn composes(&self) -> bool {
        let modifiers = self.modifiers();
        match self.here {
            Convention::Other => self.holds(ALT_RIGHT),
            Convention::Apple => {
                modifiers.has(Modifiers::ALT)
                    && !modifiers.has(Modifiers::CONTROL)
                    && !modifiers.has(Modifiers::META)
            }
        }
    }

    pub(super) fn hardware(&mut self, pressed: HardwareKey, style: &Style) -> Vec<Event> {
        let usage = pressed.usage.get();
        let Ok(hardware) = PhysicalKey::try_from(usage) else {
            tracing::debug!(usage, "ignored a key that no keyboard protocol carries");
            return Vec::new();
        };
        let repeat = match pressed.change {
            HardwareChange::Up => {
                self.hardware.remove(&usage);
                return self.lift(usage);
            }
            HardwareChange::Down => false,
            HardwareChange::Repeat => self.holds(usage),
        };
        if is_modifier(usage) {
            return self.hold(hardware, style);
        }
        self.pressed = Some(usage);
        self.hardware.insert(usage);
        let modifiers = self.modifiers();
        if usage == KEY_D && modifiers == Modifiers::CONTROL.with(Modifiers::SHIFT) {
            self.down.insert(usage, Down::Withheld);
            return Vec::new();
        }
        if *style == Style::Physical {
            return self.send(usage, hardware, modifiers, repeat);
        }
        if is_printable(usage) {
            let typed = !modifiers.has(Modifiers::CONTROL)
                && !modifiers.has(Modifiers::ALT)
                && !modifiers.has(Modifiers::META);
            let shortcut = modifiers.has(Modifiers::CONTROL)
                && !modifiers.has(Modifiers::ALT)
                && !modifiers.has(Modifiers::META);
            if typed || shortcut || self.composes() {
                self.down.insert(usage, Down::Withheld);
                return Vec::new();
            }
        }
        let logical = self.layout.get(&usage).copied().unwrap_or(usage);
        self.chord(usage, logical, modifiers, repeat, style)
    }

    pub(super) fn commands(&self, pressed: HardwareKey) -> bool {
        let usage = pressed.usage.get();
        let modifiers = self.modifiers();
        is_modifier(usage)
            || self.holds(usage)
            || modifiers.has(Modifiers::CONTROL)
            || modifiers.has(Modifiers::ALT)
            || modifiers.has(Modifiers::META)
    }

    pub(super) fn plain(&mut self, event: &InputEvent, style: &Style) -> Vec<Event> {
        let (InputEvent::KeyDown(pressed) | InputEvent::KeyUp(pressed)) = event else {
            return self.text(event, style);
        };
        let up = matches!(event, InputEvent::KeyUp(_));
        let usage = match pressed.key {
            Key::Char(letter) => plain_usage(letter),
            Key::Named(named) => named_usage(named),
        };
        let Some(usage) = usage else {
            return Vec::new();
        };
        if up {
            return if self.logical.remove(&usage) {
                self.lift(usage)
            } else {
                Vec::new()
            };
        }
        let modifiers = carried(pressed.modifiers);
        let command = modifiers.has(Modifiers::CONTROL)
            || modifiers.has(Modifiers::ALT)
            || modifiers.has(Modifiers::META);
        let composed = modifiers.has(Modifiers::CONTROL) && modifiers.has(Modifiers::ALT);
        let typed = matches!(pressed.key, Key::Char(_)) && (!command || composed);
        if typed && *style != Style::Physical {
            return Vec::new();
        }
        self.logical.insert(usage);
        self.chord(usage, usage, modifiers, pressed.repeat, style)
    }

    fn chord(
        &mut self,
        held: u16,
        usage: u16,
        modifiers: Modifiers,
        repeat: bool,
        style: &Style,
    ) -> Vec<Event> {
        let (target, wanted) = style.translate(usage, modifiers);
        self.send(held, physical(target), wanted, repeat)
    }

    fn send(
        &mut self,
        held: u16,
        key_sent: PhysicalKey,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Vec<Event> {
        self.down.insert(
            held,
            Down::Sent {
                key: key_sent,
                modifiers,
            },
        );
        let change = if repeat {
            KeyChange::Repeat
        } else {
            KeyChange::Down
        };
        vec![key(key_sent, change, modifiers)]
    }

    fn hold(&mut self, modifier: PhysicalKey, style: &Style) -> Vec<Event> {
        let usage = modifier.usage();
        if self.holds(usage) {
            return Vec::new();
        }
        if usage == ALT_RIGHT && *style != Style::Physical {
            self.down.insert(usage, Down::Withheld);
            let released = match self.down.get(&CONTROL_LEFT) {
                Some(Down::Sent { key: control, .. }) => {
                    vec![key(*control, KeyChange::Up, Modifiers::NONE)]
                }
                Some(Down::Withheld) | None => Vec::new(),
            };
            if self.holds(CONTROL_LEFT) {
                self.down.insert(CONTROL_LEFT, Down::Withheld);
            }
            return released;
        }
        if !style.forwards(usage, self.here) {
            self.down.insert(usage, Down::Withheld);
            return Vec::new();
        }
        self.down.insert(
            usage,
            Down::Sent {
                key: modifier,
                modifiers: Modifiers::NONE,
            },
        );
        vec![key(modifier, KeyChange::Down, Modifiers::NONE)]
    }

    fn lift(&mut self, usage: u16) -> Vec<Event> {
        match self.down.remove(&usage) {
            Some(Down::Sent {
                key: sent,
                modifiers,
            }) => vec![key(sent, KeyChange::Up, modifiers)],
            Some(Down::Withheld) | None => Vec::new(),
        }
    }

    fn seen(&self) -> bool {
        !self.hardware.is_empty()
    }

    fn learn(&mut self, letter: char) -> Option<u16> {
        let known = plain_usage(letter);
        if let (Some(usage), Some(pressed)) = (known, self.pressed) {
            self.layout.insert(pressed, usage);
        }
        known.or(self.pressed)
    }

    pub(super) fn text(&mut self, event: &InputEvent, style: &Style) -> Vec<Event> {
        if *style == Style::Physical {
            let pressed = matches!(event, InputEvent::KeyDown(_)) && !self.seen();
            return if pressed || matches!(event, InputEvent::KeyUp(_)) {
                self.plain(event, style)
            } else {
                Vec::new()
            };
        }
        match event {
            InputEvent::TextInput { text } | InputEvent::Ime(ImeEvent::Commit { text }) => {
                typed(text)
            }
            InputEvent::KeyDown(_) if !self.seen() => self.plain(event, style),
            InputEvent::KeyUp(_) => self.plain(event, style),
            InputEvent::KeyDown(KeyEvent {
                key: Key::Char(letter),
                modifiers,
                ..
            }) => {
                let usage = self.learn(*letter);
                let modifiers = carried(*modifiers);
                let shortcut = modifiers.has(Modifiers::CONTROL)
                    && !modifiers.has(Modifiers::ALT)
                    && !modifiers.has(Modifiers::META);
                let leaving =
                    usage == Some(KEY_D) && modifiers == Modifiers::CONTROL.with(Modifiers::SHIFT);
                let pasted = cfg!(target_arch = "wasm32")
                    && usage == Some(KEY_V)
                    && modifiers.has(Modifiers::META);
                match usage {
                    Some(usage) if (shortcut || pasted) && !leaving => {
                        let (target, wanted) = style.translate(usage, modifiers);
                        tap(target, wanted).into()
                    }
                    Some(_) | None => Vec::new(),
                }
            }
            InputEvent::KeyDown(KeyEvent {
                key: Key::Named(named),
                modifiers,
                ..
            }) if self.pressed.is_some_and(is_keypad_digit) => named_usage(*named)
                .map_or_else(Vec::new, |usage| tap(usage, carried(*modifiers)).into()),
            InputEvent::KeyDown(_)
            | InputEvent::Ime(ImeEvent::Start | ImeEvent::Update { .. } | ImeEvent::Cancel)
            | InputEvent::PointerMove(_)
            | InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::PointerCancel { .. }
            | InputEvent::PointerLeft
            | InputEvent::Scroll { .. }
            | InputEvent::Gesture { .. }
            | InputEvent::ModifiersChanged(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(_) => Vec::new(),
        }
    }
}

pub(super) fn typed(text: &str) -> Vec<Event> {
    let clean: String = text.chars().filter(|letter| !letter.is_control()).collect();
    if clean.is_empty() {
        return Vec::new();
    }
    match TypedText::try_from(clean) {
        Ok(text) => vec![Event::Text(text)],
        Err(error) => {
            tracing::info!(%error, "ignored text that is too long to type");
            Vec::new()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Transfer {
    Paste,
    Copy,
}

pub(super) fn transfer(event: &Event, there: Convention) -> Option<Transfer> {
    let Event::Key {
        key,
        change,
        modifiers,
    } = event
    else {
        return None;
    };
    let command = match there {
        Convention::Apple => Modifiers::META,
        Convention::Other => Modifiers::CONTROL,
    };
    match (key.usage(), change) {
        (KEY_V, KeyChange::Down) if modifiers.has(command) => Some(Transfer::Paste),
        (INSERT, KeyChange::Down) if modifiers.has(Modifiers::SHIFT) => Some(Transfer::Paste),
        (KEY_C | KEY_X, KeyChange::Up) if modifiers.has(command) => Some(Transfer::Copy),
        (INSERT, KeyChange::Up) if modifiers.has(Modifiers::CONTROL) => Some(Transfer::Copy),
        _ => None,
    }
}

pub(super) fn toggle(input: &InputEvent) -> bool {
    matches!(
        input,
        InputEvent::KeyDown(KeyEvent {
            key: Key::Char('d' | 'D'),
            modifiers,
            repeat: false,
        }) if *modifiers == aqua_core::Modifiers::CONTROL.union(aqua_core::Modifiers::SHIFT)
    )
}

fn mac_code(pressed: Key) -> Option<u16> {
    match pressed {
        Key::Char(letter) => PRINTABLE
            .chars()
            .position(|known| known != '\0' && known == letter.to_ascii_lowercase())
            .map(|index| u16::try_from(index).expect("invariant: the Mac key table fits in u16")),
        Key::Named(NamedKey::Function(number)) => {
            FUNCTIONS.get(usize::from(number.checked_sub(1)?)).copied()
        }
        Key::Named(named) => Some(match named {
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
            NamedKey::Insert
            | NamedKey::ContextMenu
            | NamedKey::Unidentified
            | NamedKey::Function(_) => return None,
        }),
    }
}

pub(in crate::shell::root) fn shortcut(event: &InputEvent) -> Option<Chord> {
    let InputEvent::KeyDown(pressed) = event else {
        return None;
    };
    if pressed.repeat || toggle(event) {
        return None;
    }
    let flags = u8::from(carried(pressed.modifiers));
    if matches!(pressed.key, Key::Char(_)) && flags & 0b1110 == 0 {
        return None;
    }
    Some(Chord {
        code: mac_code(pressed.key)?,
        flags,
    })
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/keys.rs"]
mod tests;
