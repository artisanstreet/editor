use super::{
    desktop::{DesktopError, Follower},
    displays::place,
    presence::OURS,
    touch::{Fingers, Stylus, TouchError},
    worker::{Resident, Worker},
};
use crate::shared::{held::Action, keys::scan_code, platform::Input};
use artisan_api::desktop::shared::{
    At, Button, ButtonChange, Displays, InputFailure, KeyChange, PhysicalKey, Wheel,
};
use std::time::{Duration, Instant};
use windows::{
    Win32::UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
            KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
            MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
            MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
            MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput,
        },
        WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN, XBUTTON1, XBUTTON2,
        },
    },
    core::Error as OsError,
};

const KEEP_TOUCHING: Duration = Duration::from_millis(50);
const TEXT_BATCH: usize = 128;
const NOTCH: i32 = 120;
const NOTCH_PIXELS: i32 = 100;

#[derive(Debug, thiserror::Error)]
enum InputError {
    #[error("reach the desktop that receives input")]
    Desktop(#[from] DesktopError),
    #[error("Windows accepted {sent} of {count} events")]
    Delivery {
        sent: u32,
        count: usize,
        #[source]
        source: OsError,
    },
    #[error("key {usage:#06x} does not exist on a Windows keyboard")]
    Key { usage: u16 },
    #[error("the display under the pointer is gone")]
    DisplayGone,
    #[error("use touch or a pen")]
    Touch(#[from] TouchError),
}

impl InputError {
    fn failure(&self) -> InputFailure {
        match self {
            Self::Desktop(error) => error.input(),
            Self::Key { .. } => InputFailure::Unsupported,
            Self::Delivery { .. } | Self::DisplayGone | Self::Touch(_) => InputFailure::Failed,
        }
    }
}

const fn keyboard(scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(0),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: OURS as usize,
            },
        },
    }
}

const fn mouse(flags: MOUSE_EVENT_FLAGS, x: i32, y: i32, value: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: x,
                dy: y,
                mouseData: value,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: OURS as usize,
            },
        },
    }
}

fn send(events: &[INPUT]) -> Result<(), InputError> {
    let size = i32::try_from(size_of::<INPUT>()).expect("invariant: an input event fits in i32");
    let sent = unsafe { SendInput(events, size) };
    if sent as usize == events.len() {
        Ok(())
    } else {
        Err(InputError::Delivery {
            sent,
            count: events.len(),
            source: OsError::from_thread(),
        })
    }
}

fn normalized(value: i32, start: i32, length: i32) -> i32 {
    let length = i64::from(length.max(1));
    let center = (i64::from(value) - i64::from(start)) * 65_536 + 32_768;
    i32::try_from((center / length).clamp(0, 65_535))
        .expect("invariant: a normalized position fits in 16 bits")
}

fn pointer(displays: &Displays, at: At) -> Result<INPUT, InputError> {
    let (x, y) = place(displays, at).ok_or(InputError::DisplayGone)?;
    let [left, top, width, height] = [
        SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
        SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN,
    ]
    .map(|metric| unsafe { GetSystemMetrics(metric) });
    Ok(mouse(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        normalized(x, left, width),
        normalized(y, top, height),
        0,
    ))
}

const fn click(button: Button, down: bool) -> INPUT {
    let (flags, value) = match (button, down) {
        (Button::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (Button::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
        (Button::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (Button::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (Button::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (Button::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (Button::Back, true) => (MOUSEEVENTF_XDOWN, XBUTTON1),
        (Button::Back, false) => (MOUSEEVENTF_XUP, XBUTTON1),
        (Button::Forward, true) => (MOUSEEVENTF_XDOWN, XBUTTON2),
        (Button::Forward, false) => (MOUSEEVENTF_XUP, XBUTTON2),
    };
    mouse(flags, 0, 0, value as u32)
}

fn key(key: PhysicalKey, change: KeyChange) -> Result<INPUT, InputError> {
    let code = scan_code(key).ok_or(InputError::Key { usage: key.usage() })?;
    let mut flags = KEYEVENTF_SCANCODE;
    if code.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if change == KeyChange::Up {
        flags |= KEYEVENTF_KEYUP;
    }
    Ok(keyboard(code.code, flags))
}

const fn turned(by: Wheel) -> (i32, i32) {
    match by {
        Wheel::Notches120 { x, y } => (x, y),
        Wheel::Pixels { x, y } => (
            x.saturating_mul(NOTCH) / NOTCH_PIXELS,
            y.saturating_mul(NOTCH) / NOTCH_PIXELS,
        ),
    }
}

#[derive(Default)]
struct Hands {
    follower: Follower,
    fingers: Option<Fingers>,
    stylus: Option<Stylus>,
    refreshed: Option<Instant>,
}

impl Hands {
    fn follow(&mut self) -> Result<(), InputError> {
        if self.follower.follow()? {
            self.fingers = None;
            self.stylus = None;
        }
        Ok(())
    }

    fn act(&mut self, action: Action, displays: &Displays) -> Result<(), InputError> {
        self.follow()?;
        match action {
            Action::Key {
                key: pressed,
                change,
            } => send(&[key(pressed, change)?]),
            Action::Text(text) => {
                let events: Vec<INPUT> = text
                    .as_str()
                    .encode_utf16()
                    .flat_map(|word| {
                        [
                            keyboard(word, KEYEVENTF_UNICODE),
                            keyboard(word, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                        ]
                    })
                    .collect();
                events.chunks(TEXT_BATCH).try_for_each(send)
            }
            Action::Move { at } => send(&[pointer(displays, at)?]),
            Action::MoveBy { x, y } => send(&[mouse(MOUSEEVENTF_MOVE, x, y, 0)]),
            Action::Button { at, button, change } => {
                let press = click(button, matches!(change, ButtonChange::Down { .. }));
                match pointer(displays, at) {
                    Ok(position) => send(&[position, press]),
                    Err(InputError::DisplayGone) if change == ButtonChange::Up => send(&[press]),
                    Err(error) => Err(error),
                }
            }
            Action::Wheel { at, by } => {
                let (x, y) = turned(by);
                let mut events = vec![pointer(displays, at)?];
                if x != 0 {
                    events.push(mouse(MOUSEEVENTF_HWHEEL, 0, 0, x.cast_unsigned()));
                }
                if y != 0 {
                    let up = y.saturating_neg();
                    events.push(mouse(MOUSEEVENTF_WHEEL, 0, 0, up.cast_unsigned()));
                }
                send(&events)
            }
            Action::Touch { contact, at, phase } => {
                let place = place(displays, at).ok_or(InputError::DisplayGone)?;
                if self.fingers.is_none() {
                    self.fingers = Some(Fingers::open()?);
                }
                let fingers = self
                    .fingers
                    .as_mut()
                    .expect("invariant: the touch device was just opened");
                fingers.touch(contact, place, phase)?;
                self.refreshed = Some(Instant::now());
                Ok(())
            }
            Action::Pen { at, phase, pen } => {
                let place = place(displays, at).ok_or(InputError::DisplayGone)?;
                if self.stylus.is_none() {
                    self.stylus = Some(Stylus::open()?);
                }
                let stylus = self
                    .stylus
                    .as_mut()
                    .expect("invariant: the pen device was just opened");
                stylus.touch(place, phase, pen)?;
                self.refreshed = Some(Instant::now());
                Ok(())
            }
        }
    }

    fn holds(&self) -> bool {
        self.fingers.as_ref().is_some_and(Fingers::hold)
            || self.stylus.as_ref().is_some_and(Stylus::holds)
    }

    fn wake(&mut self) -> Result<(), InputError> {
        self.follow()?;
        send(&[
            mouse(MOUSEEVENTF_MOVE, 1, 0, 0),
            mouse(MOUSEEVENTF_MOVE, -1, 0, 0),
        ])
    }
}

impl Resident for Hands {
    fn rest(&self) -> Option<Duration> {
        self.holds().then(|| {
            self.refreshed.map_or(KEEP_TOUCHING, |refreshed| {
                KEEP_TOUCHING.saturating_sub(refreshed.elapsed())
            })
        })
    }

    fn tick(&mut self) {
        let kept = self
            .fingers
            .as_mut()
            .map_or(Ok(()), Fingers::keep)
            .and_then(|()| self.stylus.as_mut().map_or(Ok(()), Stylus::keep));
        if let Err(error) = kept {
            tracing::debug!(error = %diagnostics::chain(&error), "keep touching the screen");
        }
        self.refreshed = Some(Instant::now());
    }
}

#[derive(Debug)]
pub struct DesktopInput(Worker<Hands>);

impl DesktopInput {
    pub(super) fn open() -> Result<Self, std::io::Error> {
        Worker::start("desktop-input", || {
            let mut hands = Hands::default();
            if let Err(error) = hands.wake() {
                tracing::debug!(error = %diagnostics::chain(&error), "wake the displays");
            }
            hands
        })
        .map(Self)
    }
}

impl Input for DesktopInput {
    async fn apply(&mut self, action: Action, displays: &Displays) -> Result<(), InputFailure> {
        let displays = displays.clone();
        self.0
            .ask(move |hands| hands.act(action, &displays))
            .await
            .map_err(|error| {
                tracing::debug!(error = %diagnostics::chain(&error), "send input to the desktop");
                error.failure()
            })
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/windows/input.rs"]
mod tests;
