use super::{
    engine::{Display, OpenError, XError},
    monitors::Arrangement,
};
use crate::shared::{
    Action,
    keys::evdev,
    platform::linux::{
        compositor::keyboard::{Chord, Keyboard, keysym},
        typing::{Stroke, strokes},
    },
};
use artisan_api::desktop::shared::{
    At, Button, ButtonChange, InputFailure, KeyChange, Phase, Wheel,
};
use kbvm::xkb::x11::{KbvmX11Ext as _, X11Error};
use std::time::{Duration, Instant};
use x11rb::{
    connection::Connection as _,
    errors::ConnectError,
    protocol::{
        xkb::{ConnectionExt as _, GetStateReply},
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT,
            KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT, ModMask, Window,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

pub(in crate::shared::platform::linux) const NOTCH_PIXELS: i32 = 100;
const NOTCH: i32 = 120;
const FRESH: Duration = Duration::from_secs(1);
const LEARN: Duration = Duration::from_millis(30);
const CORE_KEYBOARD: u16 = 0x100;
const CAPS_LOCK: u16 = 58;
const X_OFFSET: u16 = 8;

pub(super) struct Hands {
    display: Display,
    root: Window,
    wheel: (i32, i32),
    keyboard: Option<(Instant, Keyboard)>,
    finger: Option<u8>,
}

const fn button(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
        Button::Back => 8,
        Button::Forward => 9,
    }
}

pub(super) fn notches(rest: &mut i32, by: i32) -> i32 {
    if rest.signum() * by.signum() < 0 {
        *rest = 0;
    }
    let total = rest.saturating_add(by);
    *rest = total % NOTCH;
    total / NOTCH
}

fn keycode(code: u16) -> Result<u8, InputFailure> {
    u8::try_from(code + X_OFFSET).map_err(|error| {
        tracing::debug!(code, %error, "X11 has no such key");
        InputFailure::Unsupported
    })
}

fn failed(error: &XError) -> InputFailure {
    tracing::warn!(error = %diagnostics::chain(error), "send input to the X11 display");
    InputFailure::Failed
}

#[derive(Debug, thiserror::Error)]
pub(in crate::shared::platform::linux) enum LayoutError {
    #[error("connect to the X11 display")]
    Connect(#[from] ConnectError),
    #[error("read the keyboard layout from the X11 server")]
    Read(#[from] X11Error),
}

pub(in crate::shared::platform::linux) fn keymap() -> Result<String, LayoutError> {
    let (display, _) = x11rb::connect(None)?;
    display.setup_xkb_extension()?;
    let keyboard = display.get_xkb_core_device_id()?;
    Ok(display.get_xkb_keymap(keyboard)?.format().to_string())
}

fn state(display: &RustConnection) -> Result<GetStateReply, XError> {
    Ok(display.xkb_get_state(CORE_KEYBOARD)?.reply()?)
}

pub(in crate::shared::platform::linux) fn group() -> Result<u32, OpenError> {
    let (display, _) = x11rb::connect(None)?;
    display
        .xkb_use_extension(1, 0)
        .map_err(XError::from)?
        .reply()
        .map_err(XError::from)?;
    Ok(u32::from(u8::from(state(&display)?.group)))
}

fn learn() -> Result<Keyboard, InputFailure> {
    let source = keymap().map_err(|error| {
        tracing::warn!(error = %diagnostics::chain(&error), "read the X11 keyboard layout");
        InputFailure::Failed
    })?;
    Keyboard::new(source).map_err(|error| {
        tracing::warn!(error = %diagnostics::chain(&error), "understand the X11 keyboard layout");
        InputFailure::Failed
    })
}

impl Hands {
    pub(super) fn new(display: &Display, root: Window) -> Result<Self, XError> {
        display.xkb_use_extension(1, 0)?.reply()?;
        display.xtest_get_version(2, 2)?.reply()?;
        Ok(Self {
            display: Display::clone(display),
            root,
            wheel: (0, 0),
            keyboard: None,
            finger: None,
        })
    }

    fn fake(&self, kind: u8, detail: u8, x: i32, y: i32) -> Result<(), XError> {
        let place = |value: i32| {
            i16::try_from(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)))
                .expect("invariant: the value was clamped to 16 bits")
        };
        self.display.xtest_fake_input(
            kind,
            detail,
            x11rb::CURRENT_TIME,
            self.root,
            place(x),
            place(y),
            0,
        )?;
        Ok(())
    }

    fn point(&self, at: At, arrangement: &Arrangement) -> Result<(), InputFailure> {
        let monitor = arrangement.find(at.display).ok_or(InputFailure::Failed)?;
        let (x, y) = monitor.root(at.x, at.y);
        self.fake(MOTION_NOTIFY_EVENT, 0, x, y)
            .map_err(|error| failed(&error))
    }

    fn press(&self, button: u8, down: bool) -> Result<(), InputFailure> {
        let kind = if down {
            BUTTON_PRESS_EVENT
        } else {
            BUTTON_RELEASE_EVENT
        };
        self.fake(kind, button, 0, 0)
            .map_err(|error| failed(&error))
    }

    fn key(&self, code: u16, down: bool) -> Result<(), InputFailure> {
        let kind = if down {
            KEY_PRESS_EVENT
        } else {
            KEY_RELEASE_EVENT
        };
        self.fake(kind, keycode(code)?, 0, 0)
            .map_err(|error| failed(&error))
    }

    fn chord(&self, chord: &Chord) -> Result<(), InputFailure> {
        for code in &chord.modifiers {
            self.key(*code, true)?;
        }
        self.key(chord.key, true)?;
        self.key(chord.key, false)?;
        for code in chord.modifiers.iter().rev() {
            self.key(*code, false)?;
        }
        Ok(())
    }

    fn scroll(&mut self, by: Wheel) -> Result<(), InputFailure> {
        let (x, y) = match by {
            Wheel::Notches120 { x, y } => (x, y),
            Wheel::Pixels { x, y } => (
                x.saturating_mul(NOTCH) / NOTCH_PIXELS,
                y.saturating_mul(NOTCH) / NOTCH_PIXELS,
            ),
        };
        for (steps, back, forth) in [
            (notches(&mut self.wheel.1, y), 4, 5),
            (notches(&mut self.wheel.0, x), 6, 7),
        ] {
            let button = if steps < 0 { back } else { forth };
            for _ in 0..steps.unsigned_abs().min(100) {
                self.press(button, true)?;
                self.press(button, false)?;
            }
        }
        Ok(())
    }

    fn touch(
        &mut self,
        contact: u8,
        at: At,
        phase: Phase,
        arrangement: &Arrangement,
    ) -> Result<(), InputFailure> {
        match (phase, self.finger) {
            (Phase::Down, None) => {
                self.finger = Some(contact);
                self.point(at, arrangement)?;
                self.press(1, true)
            }
            (Phase::Move, Some(held)) if held == contact => self.point(at, arrangement),
            (Phase::Up | Phase::Cancel, Some(held)) if held == contact => {
                self.finger = None;
                self.point(at, arrangement)?;
                self.press(1, false)
            }
            (Phase::Down | Phase::Move | Phase::Hover, _) => Err(InputFailure::Unsupported),
            (Phase::Up | Phase::Cancel, _) => Ok(()),
        }
    }

    fn write(&mut self, text: &str) -> Result<(), InputFailure> {
        let mut keyboard = match self.keyboard.take() {
            Some((learned, keyboard)) if learned.elapsed() < FRESH => keyboard,
            Some(_) | None => learn()?,
        };
        let state = state(&self.display).map_err(|error| failed(&error))?;
        keyboard.start_from(u32::from(u8::from(state.group)));
        let capital = state.locked_mods.contains(ModMask::LOCK);
        if capital != (keyboard.held().locked & u32::from(u16::from(ModMask::LOCK)) != 0) {
            keyboard.press(CAPS_LOCK, true);
            keyboard.press(CAPS_LOCK, false);
        }
        let strokes = strokes(&keyboard, text);
        self.keyboard = Some((Instant::now(), keyboard));
        for stroke in strokes {
            match stroke {
                Stroke::Keys(chords) => {
                    for chord in &chords {
                        self.chord(chord)?;
                    }
                }
                Stroke::Missing(letter) => {
                    self.borrow_key(letter).map_err(|error| failed(&error))?;
                }
            }
        }
        Ok(())
    }

    fn borrow_key(&self, letter: char) -> Result<(), XError> {
        let setup = self.display.setup();
        let (first, last) = (setup.min_keycode, setup.max_keycode);
        let count = last - first + 1;
        let mapping = self.display.get_keyboard_mapping(first, count)?.reply()?;
        let width = usize::from(mapping.keysyms_per_keycode);
        let spare = mapping
            .keysyms
            .chunks_exact(width)
            .rposition(|symbols| symbols.iter().all(|symbol| *symbol == 0))
            .and_then(|index| u8::try_from(index).ok())
            .ok_or(XError::Missing {
                name: "an unused key",
            })?
            + first;
        let change = |symbol: u32| -> Result<(), XError> {
            self.display
                .change_keyboard_mapping(
                    1,
                    spare,
                    mapping.keysyms_per_keycode,
                    &vec![symbol; width],
                )?
                .check()?;
            self.display.sync()?;
            std::thread::sleep(LEARN);
            Ok(())
        };
        change(keysym(letter))?;
        let typed = self
            .fake(KEY_PRESS_EVENT, spare, 0, 0)
            .and_then(|()| self.fake(KEY_RELEASE_EVENT, spare, 0, 0))
            .and_then(|()| {
                self.display.sync()?;
                std::thread::sleep(LEARN);
                Ok(())
            });
        change(0)?;
        typed
    }

    pub(super) fn act(
        &mut self,
        action: &Action,
        arrangement: &Arrangement,
    ) -> Result<(), InputFailure> {
        match action {
            Action::Key { key, change } => {
                let code = evdev(*key).ok_or(InputFailure::Unsupported)?;
                match change {
                    KeyChange::Down => self.key(code, true),
                    KeyChange::Up => self.key(code, false),
                    KeyChange::Repeat => Ok(()),
                }
            }
            Action::Text(text) => self.write(text.as_str()),
            Action::Move { at } => self.point(*at, arrangement),
            Action::MoveBy { x, y } => self
                .fake(MOTION_NOTIFY_EVENT, 1, *x, *y)
                .map_err(|error| failed(&error)),
            Action::Button {
                at,
                button: which,
                change,
            } => {
                self.point(*at, arrangement)?;
                self.press(button(*which), matches!(change, ButtonChange::Down { .. }))
            }
            Action::Wheel { at, by } => {
                self.point(*at, arrangement)?;
                self.scroll(*by)
            }
            Action::Touch { contact, at, phase } => self.touch(*contact, *at, *phase, arrangement),
            Action::Pen { at, phase, pen } => match phase {
                Phase::Hover => {
                    if self.finger == Some(u8::MAX) {
                        self.touch(u8::MAX, *at, Phase::Up, arrangement)?;
                    }
                    self.point(*at, arrangement)
                }
                Phase::Down if pen.barrel => {
                    self.point(*at, arrangement)?;
                    self.press(3, true)?;
                    self.press(3, false)
                }
                Phase::Down | Phase::Move | Phase::Up | Phase::Cancel => {
                    self.touch(u8::MAX, *at, *phase, arrangement)
                }
            },
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/x11/input.rs"]
mod tests;
