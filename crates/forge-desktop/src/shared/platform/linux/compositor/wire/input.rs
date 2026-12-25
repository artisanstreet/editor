use super::{Memory, Picked, Wire, memory};
use crate::shared::{
    Action,
    keys::evdev,
    platform::linux::{
        compositor::{
            keyboard::{Chord, Held, Keyboard, SILENT, Typed, generated},
            layout::Spot,
        },
        typing::chords,
    },
};
use artisan_api::desktop::shared::{At, Button, ButtonChange, InputFailure, KeyChange, Wheel};
use std::{fs::File, os::fd::AsFd as _, os::unix::fs::FileExt as _, path::PathBuf, time::Duration};
use tokio::time::Instant;
use wayland_client::protocol::{
    wl_keyboard::KeymapFormat,
    wl_pointer::{Axis, AxisSource, ButtonState},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;

const KEYMAP_LIMIT: u32 = 8 * 1024 * 1024;
const NOTCH: f64 = 15.0;
const HAND_BACK: Duration = Duration::from_millis(300);
const UNUSED_MODIFIER: u32 = 1 << 5;

pub(crate) const fn button_code(button: Button) -> u32 {
    match button {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}

pub(crate) fn read_keymap(file: &File, size: u32) -> Result<String, std::io::Error> {
    let mut bytes = vec![0; size.min(KEYMAP_LIMIT) as usize];
    file.read_exact_at(&mut bytes, 0)?;
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

fn memory_file() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|directory| PathBuf::from(directory).join("artisan-desktop-layout.xkb"))
}

fn remember(source: &str) -> std::io::Result<()> {
    let Some(path) = memory_file() else {
        return Ok(());
    };
    let fresh = path.with_extension("new");
    std::fs::write(&fresh, source)?;
    std::fs::rename(fresh, path)
}

fn recall() -> std::io::Result<Option<String>> {
    let Some(path) = memory_file() else {
        return Ok(None);
    };
    match std::fs::read_to_string(path) {
        Ok(source) => Ok(Some(source)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn upload(keyboard: &ZwpVirtualKeyboardV1, keymap: &str) -> Result<(), InputFailure> {
    let mut bytes = keymap.as_bytes().to_vec();
    bytes.push(0);
    let written = memory(bytes.len()).and_then(|file| {
        file.write_all_at(&bytes, 0)
            .map_err(|source| super::MemoryError::Fill {
                bytes: bytes.len(),
                source,
            })?;
        Ok(file)
    });
    match written {
        Ok(file) => {
            let size = u32::try_from(bytes.len()).expect("invariant: a keymap is small");
            keyboard.keymap(KeymapFormat::XkbV1.into(), file.as_fd(), size);
            Ok(())
        }
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "share a keyboard layout");
            Err(InputFailure::Failed)
        }
    }
}

fn send(keyboard: &ZwpVirtualKeyboardV1, held: Held) {
    keyboard.modifiers(held.pressed, held.latched, held.locked, held.group);
}

fn take_over(keyboard: &ZwpVirtualKeyboardV1, held: Held, now: u32) {
    send(
        keyboard,
        Held {
            pressed: held.pressed ^ UNUSED_MODIFIER,
            ..held
        },
    );
    send(keyboard, held);
    keyboard.key(now, u32::from(SILENT), 1);
    keyboard.key(now, u32::from(SILENT), 0);
}

impl Wire {
    pub(super) fn learn_keymap(&mut self, file: &File, size: u32) {
        let source = match read_keymap(file, size) {
            Ok(source) => source,
            Err(error) => {
                tracing::warn!(%error, "read the keyboard layout of the seat");
                return;
            }
        };
        let source = if generated(&source) {
            self.use_remembered_keymap();
            return;
        } else {
            if self
                .keyboard
                .as_ref()
                .is_some_and(|known| known.source() == source)
            {
                return;
            }
            if let Err(error) = remember(&source) {
                tracing::warn!(%error, "remember the keyboard layout");
            }
            source
        };
        self.use_keymap(source);
    }

    fn use_remembered_keymap(&mut self) {
        if self.keyboard.is_some() {
            return;
        }
        match recall() {
            Ok(Some(source)) => self.use_keymap(source),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "read the remembered keyboard layout");
            }
        }
    }

    fn use_keymap(&mut self, source: String) {
        let Some(keys) = &self.keys else { return };
        match Keyboard::new(source) {
            Ok(keyboard) => {
                if let Err(error) = upload(keys, keyboard.source()) {
                    tracing::warn!(%error, "use the keyboard layout of the seat");
                    return;
                }
                self.keyboard = Some(keyboard);
            }
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "read the keyboard layout of the seat");
            }
        }
    }

    fn point(&mut self, at: At) -> Result<(), InputFailure> {
        let spot = self.layout.spot(at).ok_or(InputFailure::Failed)?;
        self.point_to(spot)
    }

    fn point_to(&mut self, spot: Spot) -> Result<(), InputFailure> {
        let pointer = self
            .virtual_pointer
            .as_ref()
            .ok_or(InputFailure::Unsupported)?;
        let place = self.layout.fraction(spot).ok_or(InputFailure::Failed)?;
        pointer.motion_absolute(self.now(), place.x, place.y, place.width, place.height);
        pointer.frame();
        self.presence.aim(Instant::now(), spot);
        Ok(())
    }

    pub(super) fn act(&mut self, action: &Action, group: Option<u32>) -> Result<(), InputFailure> {
        self.presence.inject(Instant::now());
        match action {
            Action::Key { key, change } => {
                let code = evdev(*key).ok_or(InputFailure::Unsupported)?;
                self.key(code, *change, group)
            }
            Action::Text(text) => self.write_text(text.as_str(), group),
            Action::Move { at } => self.point(*at),
            Action::MoveBy { x, y } => {
                let pointer = self
                    .virtual_pointer
                    .as_ref()
                    .ok_or(InputFailure::Unsupported)?;
                pointer.motion(self.now(), f64::from(*x), f64::from(*y));
                pointer.frame();
                self.presence.nudge(Instant::now());
                Ok(())
            }
            Action::Button { at, button, change } => {
                self.point(*at)?;
                let pointer = self
                    .virtual_pointer
                    .as_ref()
                    .ok_or(InputFailure::Unsupported)?;
                let state = match change {
                    ButtonChange::Down { .. } => ButtonState::Pressed,
                    ButtonChange::Up => ButtonState::Released,
                };
                pointer.button(self.now(), button_code(*button), state);
                pointer.frame();
                Ok(())
            }
            Action::Wheel { at, by } => {
                self.point(*at)?;
                self.scroll(*by)
            }
            Action::Touch { .. } | Action::Pen { .. } => Err(InputFailure::Unsupported),
        }
    }

    fn scroll(&mut self, by: Wheel) -> Result<(), InputFailure> {
        let now = self.now();
        let pointer = self
            .virtual_pointer
            .as_ref()
            .ok_or(InputFailure::Unsupported)?;
        match by {
            Wheel::Notches120 { x, y } => {
                for (axis, amount, rest) in [
                    (Axis::HorizontalScroll, x, &mut self.wheel.0),
                    (Axis::VerticalScroll, y, &mut self.wheel.1),
                ] {
                    *rest = rest.saturating_add(amount);
                    let notches = *rest / 120;
                    *rest %= 120;
                    if notches != 0 {
                        pointer.axis_source(AxisSource::Wheel);
                        pointer.axis_discrete(now, axis, f64::from(notches) * NOTCH, notches);
                    }
                }
            }
            Wheel::Pixels { x, y } => {
                for (axis, amount) in [(Axis::HorizontalScroll, x), (Axis::VerticalScroll, y)] {
                    if amount != 0 {
                        pointer.axis_source(AxisSource::Continuous);
                        pointer.axis(now, axis, f64::from(amount));
                    }
                }
            }
        }
        pointer.frame();
        Ok(())
    }

    fn key(
        &mut self,
        code: u16,
        change: KeyChange,
        group: Option<u32>,
    ) -> Result<(), InputFailure> {
        self.use_remembered_keymap();
        let now = self.now();
        let seat_group = self.seat_group;
        let (Some(keys), Some(keyboard)) = (&self.keys, &mut self.keyboard) else {
            return Err(InputFailure::Unsupported);
        };
        let down = match change {
            KeyChange::Down => true,
            KeyChange::Up => false,
            KeyChange::Repeat => return Ok(()),
        };
        if down {
            keyboard.start_from(group.unwrap_or(seat_group));
            send(keys, keyboard.held());
        }
        keys.key(now, u32::from(code), u32::from(down));
        send(keys, keyboard.press(code, down));
        Ok(())
    }

    fn chords(&mut self, written: &str, group: Option<u32>) -> Option<Vec<Chord>> {
        self.use_remembered_keymap();
        let keyboard = self.keyboard.as_mut()?;
        keyboard.start_from(group?);
        chords(keyboard, written)
    }

    pub(super) fn pick_keyboard(
        &mut self,
        action: &Action,
        group: Option<u32>,
    ) -> Result<Picked, InputFailure> {
        match action {
            Action::Text(text) if self.chords(text.as_str(), group).is_none() => {
                self.pick_letters(text.as_str())
            }
            Action::Key {
                change: KeyChange::Down,
                ..
            }
            | Action::Text(_) => Ok(if self.hand_back.is_some() {
                self.pick_own_keys(Instant::now());
                Picked::Another
            } else {
                Picked::Same
            }),
            Action::Key { .. }
            | Action::Move { .. }
            | Action::MoveBy { .. }
            | Action::Button { .. }
            | Action::Wheel { .. }
            | Action::Touch { .. }
            | Action::Pen { .. } => Ok(Picked::Same),
        }
    }

    fn pick_letters(&mut self, written: &str) -> Result<Picked, InputFailure> {
        let text = self.text.as_ref().ok_or(InputFailure::Unsupported)?;
        let fresh = match self.letters.plan(written).first() {
            Some(Typed {
                keymap: Some(keymap),
                ..
            }) => {
                if let Err(error) = upload(text, keymap) {
                    self.letters.forget();
                    return Err(error);
                }
                true
            }
            Some(Typed { keymap: None, .. }) | None => false,
        };
        let another = fresh || self.hand_back.is_none();
        if another {
            take_over(text, Held::default(), self.now());
            self.presence.inject(Instant::now());
        }
        self.hand_back = Some(Instant::now() + HAND_BACK);
        Ok(if another {
            Picked::Another
        } else {
            Picked::Same
        })
    }

    fn write_text(&mut self, written: &str, group: Option<u32>) -> Result<(), InputFailure> {
        if let Some(chords) = self.chords(written, group) {
            for chord in chords {
                for modifier in &chord.modifiers {
                    self.key(*modifier, KeyChange::Down, group)?;
                }
                self.key(chord.key, KeyChange::Down, group)?;
                self.key(chord.key, KeyChange::Up, group)?;
                for modifier in chord.modifiers.iter().rev() {
                    self.key(*modifier, KeyChange::Up, group)?;
                }
            }
            return Ok(());
        }
        self.write_any(written)
    }

    pub(super) fn hand_back(&mut self, now: Instant) {
        if self.hand_back.is_none_or(|until| until > now) {
            return;
        }
        self.pick_own_keys(now);
    }

    fn pick_own_keys(&mut self, now: Instant) {
        self.hand_back = None;
        if let (Some(keys), Some(keyboard)) = (&self.keys, &self.keyboard) {
            take_over(keys, keyboard.held(), self.now());
            self.presence.inject(now);
        }
    }

    fn write_any(&mut self, written: &str) -> Result<(), InputFailure> {
        let now = self.now();
        let text = self.text.as_ref().ok_or(InputFailure::Unsupported)?;
        for part in self.letters.plan(written) {
            if let Some(keymap) = &part.keymap
                && let Err(error) = upload(text, keymap)
            {
                self.letters.forget();
                return Err(error);
            }
            send(text, Held::default());
            for key in part.keys {
                text.key(now, u32::from(key), 1);
                text.key(now, u32::from(key), 0);
            }
        }
        self.hand_back = Some(Instant::now() + HAND_BACK);
        Ok(())
    }
}

pub(super) fn picture(wire: &Wire, bytes: &[u8], extent: (i32, i32, i32)) -> Option<Memory> {
    let file = memory(bytes.len()).and_then(|file| {
        file.write_all_at(bytes, 0)
            .map_err(|source| super::MemoryError::Fill {
                bytes: bytes.len(),
                source,
            })?;
        Ok(file)
    });
    match file {
        Ok(file) => wire.share(
            file,
            extent,
            wayland_client::protocol::wl_shm::Format::Argb8888,
        ),
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "draw a sharing window");
            None
        }
    }
}
