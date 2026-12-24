#[expect(
    unsafe_code,
    reason = "virtual input devices are configured through uinput ioctls"
)]
pub(super) mod uinput;

use super::{CONTACTS, Gesture, LAYOUT_RANGE, MouseButton, Place, Stylus, Tip};
use std::{
    collections::BTreeSet,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use uinput::{ABS, Axis, CAPS_LOCK, Description, Device, Event, KEY, LED, REL};

pub(super) const NAMES: [&str; 5] = [
    "Artisan remote keyboard",
    "Artisan remote pointer",
    "Artisan remote mouse",
    "Artisan remote touchscreen",
    "Artisan remote pen",
];
const SETTLE: Duration = Duration::from_millis(700);
const LEFT_CONTROL: u16 = 29;
const LEFT_SHIFT: u16 = 42;
const LEFT_ALT: u16 = 56;
const DELETE: u16 = 111;
const BUTTONS: [u16; 5] = [0x110, 0x111, 0x112, 0x113, 0x114];
const TOOL_PEN: u16 = 0x140;
const TOOL_RUBBER: u16 = 0x141;
const TOUCH: u16 = 0x14a;
const STYLUS: u16 = 0x14b;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_PRESSURE: u16 = 0x18;
const ABS_TILT_X: u16 = 0x1a;
const ABS_TILT_Y: u16 = 0x1b;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_X: u16 = 0x35;
const ABS_MT_Y: u16 = 0x36;
const ABS_MT_TRACKING: u16 = 0x39;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const REL_WHEEL_FINE: u16 = 0x0b;
const REL_HWHEEL_FINE: u16 = 0x0c;
const DIRECT: u16 = 1;
const NOTCH: i32 = 120;
const HIGHEST_KEY: u16 = 0xf8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
    #[error("create the {device}")]
    Create {
        device: &'static str,
        #[source]
        source: rustix::io::Errno,
    },
    #[error("use the {device}")]
    Emit {
        device: &'static str,
        #[source]
        source: rustix::io::Errno,
    },
    #[error("key {code} is not on the remote keyboard")]
    UnknownKey { code: u16 },
    #[error("finger {contact} is more than the touchscreen follows")]
    UnknownContact { contact: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Keyboard,
    Pointer,
    Mouse,
    Touchscreen,
    Pen,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::Keyboard => NAMES[0],
            Self::Pointer => NAMES[1],
            Self::Mouse => NAMES[2],
            Self::Touchscreen => NAMES[3],
            Self::Pen => NAMES[4],
        }
    }

    fn description(self) -> Description {
        let place = |x, y| {
            [x, y].map(|code| Axis {
                code,
                minimum: 0,
                maximum: i32::from(LAYOUT_RANGE),
                resolution: 200,
            })
        };
        let base = Description {
            name: self.name(),
            product: 1 + self as u16,
            ..Description::default()
        };
        match self {
            Self::Keyboard => Description {
                keys: (1..=HIGHEST_KEY).collect(),
                lights: vec![0, CAPS_LOCK, 2],
                ..base
            },
            Self::Pointer => Description {
                keys: BUTTONS.to_vec(),
                relative: vec![REL_WHEEL, REL_HWHEEL, REL_WHEEL_FINE, REL_HWHEEL_FINE],
                axes: place(ABS_X, ABS_Y)
                    .map(|axis| Axis {
                        resolution: 0,
                        ..axis
                    })
                    .to_vec(),
                ..base
            },
            Self::Mouse => Description {
                keys: BUTTONS[..3].to_vec(),
                relative: vec![REL_X, REL_Y],
                ..base
            },
            Self::Touchscreen => Description {
                keys: vec![TOUCH],
                axes: place(ABS_X, ABS_Y)
                    .into_iter()
                    .chain(place(ABS_MT_X, ABS_MT_Y))
                    .chain([
                        Axis {
                            code: ABS_MT_SLOT,
                            minimum: 0,
                            maximum: i32::from(CONTACTS) - 1,
                            resolution: 0,
                        },
                        Axis {
                            code: ABS_MT_TRACKING,
                            minimum: 0,
                            maximum: i32::from(u16::MAX),
                            resolution: 0,
                        },
                    ])
                    .collect(),
                properties: vec![DIRECT],
                ..base
            },
            Self::Pen => Description {
                keys: vec![TOOL_PEN, TOOL_RUBBER, TOUCH, STYLUS],
                axes: place(ABS_X, ABS_Y)
                    .into_iter()
                    .chain([
                        Axis {
                            code: ABS_PRESSURE,
                            minimum: 0,
                            maximum: 1024,
                            resolution: 0,
                        },
                        Axis {
                            code: ABS_TILT_X,
                            minimum: -90,
                            maximum: 90,
                            resolution: 57,
                        },
                        Axis {
                            code: ABS_TILT_Y,
                            minimum: -90,
                            maximum: 90,
                            resolution: 57,
                        },
                    ])
                    .collect(),
                properties: vec![DIRECT],
                ..base
            },
        }
    }
}

const fn key(code: u16, down: bool) -> Event {
    Event {
        kind: KEY,
        code,
        value: down as i32,
    }
}

const fn relative(code: u16, value: i32) -> Event {
    Event {
        kind: REL,
        code,
        value,
    }
}

const fn absolute(code: u16, value: i32) -> Event {
    Event {
        kind: ABS,
        code,
        value,
    }
}

fn button(button: MouseButton) -> u16 {
    BUTTONS[match button {
        MouseButton::Left => 0,
        MouseButton::Right => 1,
        MouseButton::Middle => 2,
        MouseButton::Back => 3,
        MouseButton::Forward => 4,
    }]
}

#[derive(Debug, Default)]
pub(super) struct Translator {
    left_over: (i32, i32),
    fingers: BTreeSet<u8>,
    tracking: u16,
    tool: Option<u16>,
}

impl Translator {
    fn notches(rest: &mut i32, by: i32) -> i32 {
        if rest.signum() * by.signum() < 0 {
            *rest = 0;
        }
        let total = rest.saturating_add(by);
        *rest = total % NOTCH;
        total / NOTCH
    }

    fn wheel(&mut self, x: i32, y: i32) -> Vec<Event> {
        let (x, y) = (x.clamp(-12_000, 12_000), y.clamp(-12_000, 12_000));
        let mut events = Vec::new();
        for (by, rest, fine, coarse) in [
            (-y, &mut self.left_over.1, REL_WHEEL_FINE, REL_WHEEL),
            (x, &mut self.left_over.0, REL_HWHEEL_FINE, REL_HWHEEL),
        ] {
            if by == 0 {
                continue;
            }
            events.push(relative(fine, by));
            let notches = Self::notches(rest, by);
            if notches != 0 {
                events.push(relative(coarse, notches));
            }
        }
        events
    }

    fn finger(&mut self, contact: u8, place: Option<Place>) -> Vec<Event> {
        let mut events = vec![absolute(ABS_MT_SLOT, i32::from(contact))];
        let first = self.fingers.is_empty();
        if let Some(place) = place {
            if self.fingers.insert(contact) {
                self.tracking = self.tracking.wrapping_add(1);
                events.push(absolute(ABS_MT_TRACKING, i32::from(self.tracking)));
            }
            events.push(absolute(ABS_MT_X, i32::from(place.x)));
            events.push(absolute(ABS_MT_Y, i32::from(place.y)));
            if first {
                events.push(key(TOUCH, true));
            }
            if self.fingers.first() == Some(&contact) {
                events.push(absolute(ABS_X, i32::from(place.x)));
                events.push(absolute(ABS_Y, i32::from(place.y)));
            }
        } else {
            if !self.fingers.remove(&contact) {
                return Vec::new();
            }
            events.push(absolute(ABS_MT_TRACKING, -1));
            if self.fingers.is_empty() {
                events.push(key(TOUCH, false));
            }
        }
        events
    }

    fn pen(&mut self, stylus: Stylus) -> Vec<Event> {
        let wanted = match stylus.tip {
            Tip::Away => None,
            Tip::Near | Tip::Touching { .. } => {
                Some(if stylus.eraser { TOOL_RUBBER } else { TOOL_PEN })
            }
        };
        let mut events = Vec::new();
        if let Some(tool) = self.tool
            && wanted != Some(tool)
        {
            events.extend([
                absolute(ABS_PRESSURE, 0),
                key(TOUCH, false),
                key(STYLUS, false),
                key(tool, false),
            ]);
        }
        if let Some(tool) = wanted {
            let pressure = if let Tip::Touching { pressure } = stylus.tip {
                Some(i32::from(pressure.clamp(1, 1024)))
            } else {
                None
            };
            if self.tool != wanted {
                events.push(key(tool, true));
            }
            events.extend([
                absolute(ABS_X, i32::from(stylus.place.x)),
                absolute(ABS_Y, i32::from(stylus.place.y)),
                absolute(ABS_TILT_X, i32::from(stylus.tilt_x)),
                absolute(ABS_TILT_Y, i32::from(stylus.tilt_y)),
                absolute(ABS_PRESSURE, pressure.unwrap_or(0)),
                key(TOUCH, pressure.is_some()),
                key(STYLUS, stylus.barrel),
            ]);
        }
        self.tool = wanted;
        events
    }

    pub(super) fn translate(&mut self, gesture: Gesture) -> Result<(Kind, Vec<Event>), InputError> {
        Ok(match gesture {
            Gesture::Key { code, .. } if !(1..=HIGHEST_KEY).contains(&code) => {
                return Err(InputError::UnknownKey { code });
            }
            Gesture::Finger { contact, .. } if contact >= CONTACTS => {
                return Err(InputError::UnknownContact { contact });
            }
            Gesture::Key { code, down } => (Kind::Keyboard, vec![key(code, down)]),
            Gesture::Point(place) => (
                Kind::Pointer,
                vec![
                    absolute(ABS_X, i32::from(place.x)),
                    absolute(ABS_Y, i32::from(place.y)),
                ],
            ),
            Gesture::Nudge { x, y } => (Kind::Mouse, vec![relative(REL_X, x), relative(REL_Y, y)]),
            Gesture::Button {
                button: which,
                down,
            } => (Kind::Pointer, vec![key(button(which), down)]),
            Gesture::Wheel { x, y } => (Kind::Pointer, self.wheel(x, y)),
            Gesture::Finger { contact, place } => (Kind::Touchscreen, self.finger(contact, place)),
            Gesture::Pen(stylus) => (Kind::Pen, self.pen(stylus)),
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct Devices {
    keyboard: OnceLock<Device>,
    pointer: OnceLock<Device>,
    mouse: OnceLock<Device>,
    touchscreen: OnceLock<Device>,
    pen: OnceLock<Device>,
    translator: Translator,
    caps_lock: bool,
}

impl Devices {
    const fn slot(&self, kind: Kind) -> &OnceLock<Device> {
        match kind {
            Kind::Keyboard => &self.keyboard,
            Kind::Pointer => &self.pointer,
            Kind::Mouse => &self.mouse,
            Kind::Touchscreen => &self.touchscreen,
            Kind::Pen => &self.pen,
        }
    }

    fn device(&self, kind: Kind) -> Result<&Device, InputError> {
        let slot = self.slot(kind);
        if let Some(device) = slot.get() {
            return Ok(device);
        }
        let device = Device::create(&kind.description()).map_err(|source| InputError::Create {
            device: kind.name(),
            source,
        })?;
        tracing::info!(device = kind.name(), "create a virtual input device");
        std::thread::sleep(SETTLE);
        Ok(slot.get_or_init(|| device))
    }

    pub(super) fn prepare(&self) -> Result<(), InputError> {
        [Kind::Keyboard, Kind::Pointer, Kind::Mouse]
            .into_iter()
            .try_for_each(|kind| self.device(kind).map(|_| ()))
    }

    fn emit(&self, kind: Kind, events: &[Event]) -> Result<(), InputError> {
        if events.is_empty() {
            return Ok(());
        }
        self.device(kind)?
            .emit(events)
            .map_err(|source| InputError::Emit {
                device: kind.name(),
                source,
            })
    }

    pub(super) fn act(&mut self, gesture: Gesture) -> Result<(), InputError> {
        let (kind, events) = self.translator.translate(gesture)?;
        self.emit(kind, &events)
    }

    pub(super) fn wake(&self) -> Result<(), InputError> {
        self.emit(Kind::Mouse, &[relative(REL_X, 1)])?;
        self.emit(Kind::Mouse, &[relative(REL_X, -1)])?;
        self.emit(Kind::Keyboard, &[key(LEFT_SHIFT, true)])?;
        self.emit(Kind::Keyboard, &[key(LEFT_SHIFT, false)])
    }

    pub(super) fn caps_lock(&mut self) -> Result<bool, InputError> {
        let Some(keyboard) = self.keyboard.get() else {
            return Ok(false);
        };
        let heard = keyboard.heard().map_err(|source| InputError::Emit {
            device: Kind::Keyboard.name(),
            source,
        })?;
        for event in heard {
            if event.kind == LED && event.code == CAPS_LOCK {
                self.caps_lock = event.value != 0;
            }
        }
        Ok(self.caps_lock)
    }
}

pub(super) fn devices() -> MutexGuard<'static, Devices> {
    static DEVICES: OnceLock<Mutex<Devices>> = OnceLock::new();
    DEVICES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(in crate::platform::linux) fn attention() -> Result<(), InputError> {
    let devices = devices();
    let chord = [LEFT_CONTROL, LEFT_ALT, DELETE];
    for code in chord {
        devices.emit(Kind::Keyboard, &[key(code, true)])?;
    }
    for code in chord.into_iter().rev() {
        devices.emit(Kind::Keyboard, &[key(code, false)])?;
    }
    Ok(())
}

#[derive(Debug, Default)]
pub(super) struct Pressed {
    keys: BTreeSet<u16>,
    buttons: Vec<MouseButton>,
    fingers: BTreeSet<u8>,
    pen: Option<Stylus>,
}

impl Pressed {
    pub(super) fn note(&mut self, gesture: Gesture) {
        match gesture {
            Gesture::Key { code, down: true } => {
                self.keys.insert(code);
            }
            Gesture::Key { code, down: false } => {
                self.keys.remove(&code);
            }
            Gesture::Button { button, down } => {
                self.buttons.retain(|held| *held != button);
                if down {
                    self.buttons.push(button);
                }
            }
            Gesture::Finger {
                contact,
                place: Some(_),
            } => {
                self.fingers.insert(contact);
            }
            Gesture::Finger {
                contact,
                place: None,
            } => {
                self.fingers.remove(&contact);
            }
            Gesture::Pen(stylus) => {
                self.pen = (stylus.tip != Tip::Away).then_some(stylus);
            }
            Gesture::Point(_) | Gesture::Nudge { .. } | Gesture::Wheel { .. } => {}
        }
    }

    pub(super) fn release(self) -> Vec<Gesture> {
        let keys = self
            .keys
            .into_iter()
            .map(|code| Gesture::Key { code, down: false });
        let buttons = self.buttons.into_iter().map(|button| Gesture::Button {
            button,
            down: false,
        });
        let fingers = self.fingers.into_iter().map(|contact| Gesture::Finger {
            contact,
            place: None,
        });
        let pen = self.pen.into_iter().map(|stylus| {
            Gesture::Pen(Stylus {
                tip: Tip::Away,
                ..stylus
            })
        });
        keys.chain(buttons).chain(fingers).chain(pen).collect()
    }
}

#[cfg(test)]
#[path = "../../../../tests/platform/linux/device/input.rs"]
mod tests;
