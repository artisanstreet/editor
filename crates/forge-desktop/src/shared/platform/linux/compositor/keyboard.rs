use kbvm::{
    Components, Keycode, Keysym, ModifierMask,
    state_machine::{Direction, State, StateMachine},
    xkb::{
        self, Keymap,
        diagnostic::{Diagnostic, DiagnosticKind},
        keymap::{Action, KeyTypeMapping},
    },
};
use std::{collections::BTreeMap, fmt::Write as _};

const TEXT_NAME: &str = "artisan_text";
const SPACE: u16 = 57;
pub(crate) const SILENT: u16 = 240;
const SHIFT: u16 = 247;

#[derive(Debug, thiserror::Error)]
pub(crate) enum KeymapError {
    #[error("read the keyboard layout: {kind:?}")]
    Parse {
        kind: DiagnosticKind,
        #[source]
        source: Box<Diagnostic>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub pressed: u32,
    pub latched: u32,
    pub locked: u32,
    pub group: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chord {
    pub modifiers: Vec<u16>,
    pub key: u16,
}

impl Chord {
    const fn simpler(&self, than: &Self) -> bool {
        self.modifiers.len() < than.modifiers.len()
    }
}

pub(crate) struct Keyboard {
    source: String,
    keymap: Keymap,
    state: State,
    machine: StateMachine,
    components: Components,
    groups: u32,
    base: u32,
}

impl std::fmt::Debug for Keyboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keyboard")
            .field("groups", &self.groups)
            .field("base", &self.base)
            .field("components", &self.components)
            .finish_non_exhaustive()
    }
}

pub(crate) fn generated(source: &str) -> bool {
    source.contains(TEXT_NAME)
}

fn evdev(code: Keycode) -> Option<u16> {
    u16::try_from(code.to_evdev()).ok()
}

impl Keyboard {
    pub(crate) fn new(source: String) -> Result<Self, KeymapError> {
        let context = xkb::Context::default();
        let keymap = context
            .keymap_from_bytes(xkb::diagnostic::WriteToLog, None, source.as_bytes())
            .map_err(|error| KeymapError::Parse {
                kind: error.kind(),
                source: Box::new(error),
            })?;
        let machine = keymap.to_builder().build_state_machine();
        let groups = keymap
            .keys()
            .map(|key| key.groups().count())
            .max()
            .map_or(1, |count| {
                u32::try_from(count).expect("invariant: a keymap has at most 32 groups")
            })
            .max(1);
        Ok(Self {
            source,
            keymap,
            state: machine.create_state(),
            machine,
            components: Components::default(),
            groups,
            base: 0,
        })
    }

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn start_from(&mut self, group: u32) {
        self.base = group % self.groups;
    }

    pub(crate) fn follow(&mut self, locked: u32, group: u32) {
        self.components = Components::default();
        self.components.mods_locked = ModifierMask(locked);
        self.start_from(group);
    }

    pub(crate) fn press(&mut self, key: u16, down: bool) -> Held {
        let mut events = Vec::new();
        let direction = if down { Direction::Down } else { Direction::Up };
        self.machine.handle_key(
            &mut self.state,
            &mut events,
            Keycode::from_evdev(u32::from(key)),
            direction,
        );
        for event in events {
            self.components.apply_event(event);
        }
        self.held()
    }

    pub(crate) fn held(&self) -> Held {
        Held {
            pressed: self.components.mods_pressed.0,
            latched: self.components.mods_latched.0,
            locked: self.components.mods_locked.0,
            group: self.group(),
        }
    }

    pub(crate) fn group(&self) -> u32 {
        (self.base + self.components.group.0) % self.groups
    }

    fn holders(&self) -> BTreeMap<u32, u16> {
        let mut holders = BTreeMap::new();
        for key in self.keymap.keys() {
            let Some(code) = evdev(key.keycode()) else {
                continue;
            };
            for level in key
                .groups()
                .flatten()
                .flat_map(|group| group.levels().take(1))
            {
                for action in level.actions() {
                    if let Action::ModsSet(set) = action {
                        let ModifierMask(mask) = set.mask();
                        if mask.is_power_of_two() {
                            holders.entry(mask).or_insert(code);
                        }
                    }
                }
            }
        }
        holders
    }

    fn visit(&self, mut found: impl FnMut(Keysym, Chord)) {
        let holders = self.holders();
        let active = self.group();
        let locked = self.components.mods_locked.0;
        for key in self.keymap.keys() {
            let groups: Vec<_> = key.groups().collect();
            let Some(code) = evdev(key.keycode()) else {
                continue;
            };
            let Some(wanted) = u32::try_from(groups.len())
                .ok()
                .filter(|count| *count > 0)
                .map(|count| active % count)
            else {
                continue;
            };
            let Some(Some(group)) = groups.get(wanted as usize) else {
                continue;
            };
            let levels: Vec<_> = group.levels().collect();
            let kind = group.ty();
            let seen = kind.mask().0;
            let fixed = locked & seen;
            let bits: Vec<u32> = holders
                .keys()
                .copied()
                .filter(|bit| seen & bit != 0 && fixed & bit == 0)
                .collect();
            for choice in 0..1_u32 << bits.len() {
                let pressed: Vec<u32> = bits
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| choice & (1 << index) != 0)
                    .map(|(_, bit)| *bit)
                    .collect();
                let total = pressed.iter().fold(fixed, |mask, bit| mask | bit);
                let level = kind
                    .mappings()
                    .find(|mapping| mapping.mask().0 == total)
                    .map_or(0, KeyTypeMapping::level);
                let Some([symbol]) = levels.get(level).map(|level| level.symbols()) else {
                    continue;
                };
                found(
                    *symbol,
                    Chord {
                        modifiers: pressed.iter().map(|bit| holders[bit]).collect(),
                        key: code,
                    },
                );
            }
        }
    }

    pub(crate) fn letters(&self) -> BTreeMap<char, Chord> {
        let mut known: BTreeMap<char, Chord> = BTreeMap::new();
        self.visit(|symbol, chord| {
            if let Some(letter) = symbol.char()
                && known.get(&letter).is_none_or(|best| chord.simpler(best))
            {
                known.insert(letter, chord);
            }
        });
        known
    }

    pub(crate) fn symbol(&self, wanted: u32) -> Option<Chord> {
        let mut best: Option<Chord> = None;
        self.visit(|symbol, chord| {
            if symbol.0 == wanted && best.as_ref().is_none_or(|known| chord.simpler(known)) {
                best = Some(chord);
            }
        });
        best
    }
}

#[derive(Debug, Default)]
pub(crate) struct TextKeys {
    letters: Vec<char>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Typed {
    pub keymap: Option<String>,
    pub keys: Vec<u16>,
}

fn slot(index: usize) -> Option<u16> {
    (16..=27)
        .chain(30..=41)
        .chain(43..=53)
        .chain(2..=13)
        .chain(195..SILENT)
        .chain(SILENT + 1..SHIFT)
        .nth(index)
}

const SLOTS: usize = 12 + 12 + 11 + 12 + 51;

impl TextKeys {
    pub(crate) fn plan(&mut self, text: &str) -> Vec<Typed> {
        let mut plan = Vec::new();
        let mut rest = text.chars().peekable();
        while rest.peek().is_some() {
            let mut batch = Vec::new();
            let mut added = false;
            while let Some(&letter) = rest.peek() {
                if letter != ' ' && !self.letters.contains(&letter) {
                    if self.letters.len() == SLOTS {
                        break;
                    }
                    self.letters.push(letter);
                    added = true;
                }
                batch.push(letter);
                rest.next();
            }
            if batch.is_empty() {
                self.letters.clear();
                continue;
            }
            plan.push(Typed {
                keymap: added.then(|| self.keymap()),
                keys: batch.into_iter().map(|letter| self.key(letter)).collect(),
            });
        }
        plan
    }

    pub(crate) fn forget(&mut self) {
        self.letters.clear();
    }

    fn key(&self, letter: char) -> u16 {
        if letter == ' ' {
            return SPACE;
        }
        self.letters
            .iter()
            .position(|known| *known == letter)
            .and_then(slot)
            .expect("invariant: every planned letter has a key")
    }

    fn keymap(&self) -> String {
        let mut codes = String::new();
        let mut symbols = String::new();
        let keys = std::iter::once((SPACE, ' ')).chain(self.letters.iter().enumerate().map(
            |(index, letter)| {
                let code = slot(index).expect("invariant: letters never outgrow the slots");
                (code, *letter)
            },
        ));
        for (index, (code, letter)) in keys.enumerate() {
            writeln!(codes, "<T{index}> = {};", code + 8)
                .expect("invariant: writing to a string succeeds");
            writeln!(
                symbols,
                "key <T{index}> {{ [ U{:04X} ] }};",
                u32::from(letter)
            )
            .expect("invariant: writing to a string succeeds");
        }
        writeln!(codes, "<TS> = {};", SHIFT + 8).expect("invariant: writing to a string succeeds");
        writeln!(
            symbols,
            "key <TS> {{ [ Shift_L ] }};\nmodifier_map Shift {{ <TS> }};"
        )
        .expect("invariant: writing to a string succeeds");
        format!(
            "xkb_keymap {{\n\
             xkb_keycodes \"{TEXT_NAME}\" {{\nminimum = 8;\nmaximum = 255;\n{codes}}};\n\
             xkb_types \"{TEXT_NAME}\" {{ include \"complete\" }};\n\
             xkb_compatibility \"{TEXT_NAME}\" {{ include \"complete\" }};\n\
             xkb_symbols \"{TEXT_NAME}\" {{\n{symbols}}};\n\
             }};\n"
        )
    }
}

pub(crate) fn keysym(letter: char) -> u32 {
    Keysym::from_char(letter).0
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/compositor/keyboard.rs"]
mod tests;
