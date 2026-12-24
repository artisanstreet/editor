use super::desktop;
use crate::{
    controls::{Action, Key},
    frame::Size,
};
use artisan_api::desktop::Button;
use windows::{
    Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
        MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
    },
    core::Error as OsError,
};

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("the shared desktop is unavailable")]
    Desktop(#[from] desktop::Error),
    #[error("Windows accepted {sent} of {count} input events")]
    Delivery {
        sent: u32,
        count: usize,
        #[source]
        source: OsError,
    },
}

fn key(scan: u16, flags: KEYBD_EVENT_FLAGS, down: bool) -> INPUT {
    let flags = if down { flags } else { flags | KEYEVENTF_KEYUP };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: scan,
                dwFlags: flags,
                ..KEYBDINPUT::default()
            },
        },
    }
}

fn physical(code: Key, down: bool) -> INPUT {
    let (scan, extended) = code.scan();
    let flags = if extended {
        KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY
    } else {
        KEYEVENTF_SCANCODE
    };
    key(scan, flags, down)
}

fn mouse(flags: MOUSE_EVENT_FLAGS, x: i32, y: i32, value: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: x,
                dy: y,
                mouseData: value.cast_unsigned(),
                dwFlags: flags,
                ..MOUSEINPUT::default()
            },
        },
    }
}

fn absolute(value: u32, dimension: u32) -> i32 {
    let center = (value * 65_536 + 32_768) / dimension;
    i32::try_from(center.min(65_535))
        .expect("invariant: an absolute pointer coordinate fits 16 bits")
}

fn button_event(button: Button, down: bool) -> INPUT {
    let flag = match (button, down) {
        (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (Button::Left, false) => MOUSEEVENTF_LEFTUP,
        (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
    };
    mouse(flag, 0, 0, 0)
}

fn send(events: &[INPUT]) -> Result<(), Error> {
    let bytes = i32::try_from(size_of::<INPUT>())
        .expect("invariant: the Win32 input structure fits an int");
    let sent = unsafe { SendInput(events, bytes) };
    if sent as usize != events.len() {
        return Err(Error::Delivery {
            sent,
            count: events.len(),
            source: OsError::from_thread(),
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Key(Key),
    Button(Button),
}

impl Held {
    fn apply(self, down: bool) -> INPUT {
        match self {
            Self::Key(code) => physical(code, down),
            Self::Button(button) => button_event(button, down),
        }
    }
}

#[derive(Default)]
pub(super) struct Input(Vec<Held>);

impl Input {
    fn press(&mut self, held: Held, down: bool) -> Result<(), Error> {
        send(&[held.apply(down)])?;
        if down && !self.0.contains(&held) {
            self.0.push(held);
        }
        if !down {
            self.0.retain(|key| *key != held);
        }
        Ok(())
    }

    pub(super) fn apply(&mut self, size: Size, action: Action) -> Result<(), Error> {
        desktop::active()?;
        match action {
            Action::Move(x, y) => {
                let (width, height) = size.dimensions();
                send(&[mouse(
                    MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE,
                    absolute(x, width),
                    absolute(y, height),
                    0,
                )])
            }
            Action::Button(button, down) => self.press(Held::Button(button), down),
            Action::Key(code, down) => self.press(Held::Key(code), down),
            Action::Wheel(x, y) => {
                if x != 0 {
                    send(&[mouse(MOUSEEVENTF_HWHEEL, 0, 0, x)])?;
                }
                if y != 0 {
                    send(&[mouse(MOUSEEVENTF_WHEEL, 0, 0, y.saturating_neg())])?;
                }
                Ok(())
            }
            Action::Text(text) => {
                let mut events = Vec::with_capacity(128);
                for word in text.encode_utf16() {
                    events.push(key(word, KEYEVENTF_UNICODE, true));
                    events.push(key(word, KEYEVENTF_UNICODE, false));
                    if events.len() == 128 {
                        desktop::active()?;
                        send(&events)?;
                        events.clear();
                    }
                }
                if !events.is_empty() {
                    send(&events)?;
                }
                Ok(())
            }
            Action::Read | Action::Write(_) => {
                unreachable!("clipboard actions use the Windows clipboard")
            }
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        if let Err(error) = desktop::active() {
            tracing::info!(
                error = %diagnostics::chain(&error),
                "the desktop switched while input was held"
            );
            return;
        }
        for held in self.0.drain(..).rev() {
            if let Err(error) = send(&[held.apply(false)]) {
                tracing::warn!(
                    error = %diagnostics::chain(&error),
                    "release Windows desktop input"
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/windows/input.rs"]
mod tests;
