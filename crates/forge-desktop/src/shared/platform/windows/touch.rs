use artisan_api::desktop::shared::{Pen, Phase};
use std::collections::BTreeMap;
use windows::{
    Win32::{
        Foundation::{POINT, RECT},
        UI::{
            Controls::{
                CreateSyntheticPointerDevice, DestroySyntheticPointerDevice,
                HSYNTHETICPOINTERDEVICE, POINTER_FEEDBACK_DEFAULT, POINTER_TYPE_INFO,
                POINTER_TYPE_INFO_0,
            },
            Input::Pointer::{
                InjectSyntheticPointerInput, POINTER_FLAG_CANCELED, POINTER_FLAG_DOWN,
                POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE, POINTER_FLAG_NONE, POINTER_FLAG_UP,
                POINTER_FLAG_UPDATE, POINTER_FLAGS, POINTER_INFO, POINTER_PEN_INFO,
                POINTER_TOUCH_INFO,
            },
            WindowsAndMessaging::{
                PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_FLAG_NONE,
                PEN_MASK_PRESSURE, PEN_MASK_TILT_X, PEN_MASK_TILT_Y, POINTER_INPUT_TYPE, PT_PEN,
                PT_TOUCH, TOUCH_FLAG_NONE, TOUCH_MASK_CONTACTAREA,
            },
        },
    },
    core::Error as OsError,
};

const MOST_FINGERS: usize = 10;
const FINGER: i32 = 4;

type Place = (i32, i32);

#[derive(Debug, thiserror::Error)]
pub(super) enum TouchError {
    #[error("create a touch or pen device")]
    Open(#[source] OsError),
    #[error("send touch or pen input")]
    Send(#[source] OsError),
    #[error("more than {MOST_FINGERS} fingers touch the screen")]
    TooManyFingers,
}

struct Device(HSYNTHETICPOINTERDEVICE);

impl Drop for Device {
    fn drop(&mut self) {
        unsafe { DestroySyntheticPointerDevice(self.0) };
    }
}

impl Device {
    fn open(kind: POINTER_INPUT_TYPE, contacts: usize) -> Result<Self, TouchError> {
        let contacts = u32::try_from(contacts).expect("invariant: a hand has few fingers");
        unsafe { CreateSyntheticPointerDevice(kind, contacts, POINTER_FEEDBACK_DEFAULT) }
            .map(Self)
            .map_err(TouchError::Open)
    }

    fn send(&self, contacts: &[POINTER_TYPE_INFO]) -> Result<(), TouchError> {
        unsafe { InjectSyntheticPointerInput(self.0, contacts) }.map_err(TouchError::Send)
    }
}

fn flags(phase: Phase) -> POINTER_FLAGS {
    match phase {
        Phase::Hover => POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE,
        Phase::Down => POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN,
        Phase::Move => POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_UPDATE,
        Phase::Up => POINTER_FLAG_UP,
        Phase::Cancel => POINTER_FLAG_UP | POINTER_FLAG_CANCELED,
    }
}

fn information(
    kind: POINTER_INPUT_TYPE,
    id: u32,
    (x, y): Place,
    flags: POINTER_FLAGS,
) -> POINTER_INFO {
    POINTER_INFO {
        pointerType: kind,
        pointerId: id,
        pointerFlags: flags,
        ptPixelLocation: POINT { x, y },
        ..POINTER_INFO::default()
    }
}

fn finger(id: u32, place: Place, phase: Phase) -> POINTER_TYPE_INFO {
    let (x, y) = place;
    POINTER_TYPE_INFO {
        r#type: PT_TOUCH,
        Anonymous: POINTER_TYPE_INFO_0 {
            touchInfo: POINTER_TOUCH_INFO {
                pointerInfo: information(PT_TOUCH, id, place, flags(phase)),
                touchFlags: TOUCH_FLAG_NONE,
                touchMask: TOUCH_MASK_CONTACTAREA,
                rcContact: RECT {
                    left: x - FINGER,
                    top: y - FINGER,
                    right: x + FINGER,
                    bottom: y + FINGER,
                },
                ..POINTER_TOUCH_INFO::default()
            },
        },
    }
}

fn slot(taken: &BTreeMap<u8, (u32, Place)>) -> Option<u32> {
    (0..u32::try_from(MOST_FINGERS).expect("invariant: a hand has few fingers"))
        .find(|slot| taken.values().all(|(used, _)| used != slot))
}

pub(super) struct Fingers {
    device: Device,
    down: BTreeMap<u8, (u32, Place)>,
}

impl Fingers {
    pub(super) fn open() -> Result<Self, TouchError> {
        Ok(Self {
            device: Device::open(PT_TOUCH, MOST_FINGERS)?,
            down: BTreeMap::new(),
        })
    }

    pub(super) fn hold(&self) -> bool {
        !self.down.is_empty()
    }

    pub(super) fn touch(
        &mut self,
        contact: u8,
        place: Place,
        phase: Phase,
    ) -> Result<(), TouchError> {
        let known = self.down.get(&contact).map(|(slot, _)| *slot);
        let id = match (known, phase) {
            (Some(id), Phase::Down | Phase::Move | Phase::Up | Phase::Cancel) => id,
            (None, Phase::Down) => slot(&self.down).ok_or(TouchError::TooManyFingers)?,
            (None, Phase::Move | Phase::Up | Phase::Cancel) | (_, Phase::Hover) => return Ok(()),
        };
        let contacts: Vec<POINTER_TYPE_INFO> = self
            .down
            .iter()
            .filter(|(other, _)| **other != contact)
            .map(|(_, (id, place))| finger(*id, *place, Phase::Move))
            .chain([finger(id, place, phase)])
            .collect();
        match phase {
            Phase::Down | Phase::Move => {
                self.down.insert(contact, (id, place));
            }
            Phase::Up | Phase::Cancel | Phase::Hover => {
                self.down.remove(&contact);
            }
        }
        self.device.send(&contacts)
    }

    pub(super) fn keep(&mut self) -> Result<(), TouchError> {
        if self.down.is_empty() {
            return Ok(());
        }
        let contacts: Vec<POINTER_TYPE_INFO> = self
            .down
            .values()
            .map(|(id, place)| finger(*id, *place, Phase::Move))
            .collect();
        self.device.send(&contacts)
    }
}

fn stroke(place: Place, phase: Phase, pen: Pen) -> POINTER_TYPE_INFO {
    let mut drawn = PEN_FLAG_NONE;
    if pen.barrel {
        drawn |= PEN_FLAG_BARREL;
    }
    if pen.eraser {
        drawn |= PEN_FLAG_INVERTED | PEN_FLAG_ERASER;
    }
    POINTER_TYPE_INFO {
        r#type: PT_PEN,
        Anonymous: POINTER_TYPE_INFO_0 {
            penInfo: POINTER_PEN_INFO {
                pointerInfo: information(PT_PEN, 0, place, flags(phase)),
                penFlags: drawn,
                penMask: PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y,
                pressure: u32::from(u16::from(pen.pressure)),
                rotation: 0,
                tiltX: i32::from(pen.tilt_x).clamp(-90, 90),
                tiltY: i32::from(pen.tilt_y).clamp(-90, 90),
            },
        },
    }
}

#[derive(Clone, Copy)]
enum Tip {
    Away,
    Near(Place, Pen),
    Down(Place, Pen),
}

pub(super) struct Stylus {
    device: Device,
    tip: Tip,
}

impl Stylus {
    pub(super) fn open() -> Result<Self, TouchError> {
        Ok(Self {
            device: Device::open(PT_PEN, 1)?,
            tip: Tip::Away,
        })
    }

    pub(super) const fn holds(&self) -> bool {
        matches!(self.tip, Tip::Near(..) | Tip::Down(..))
    }

    pub(super) fn touch(&mut self, place: Place, phase: Phase, pen: Pen) -> Result<(), TouchError> {
        let (sent, tip) = match (self.tip, phase) {
            (Tip::Down(..), Phase::Hover) => {
                self.device.send(&[stroke(place, Phase::Up, pen)])?;
                (Some(flags(Phase::Hover)), Tip::Near(place, pen))
            }
            (Tip::Away | Tip::Near(..), Phase::Hover) => {
                (Some(flags(Phase::Hover)), Tip::Near(place, pen))
            }
            (Tip::Away | Tip::Near(..), Phase::Down | Phase::Move) => {
                (Some(flags(Phase::Down)), Tip::Down(place, pen))
            }
            (Tip::Down(..), Phase::Down | Phase::Move) => {
                (Some(flags(Phase::Move)), Tip::Down(place, pen))
            }
            (Tip::Down(..), Phase::Up | Phase::Cancel) => (Some(flags(phase)), Tip::Away),
            (Tip::Near(..), Phase::Up | Phase::Cancel) => {
                (Some(POINTER_FLAG_NONE | POINTER_FLAG_UPDATE), Tip::Away)
            }
            (Tip::Away, Phase::Up | Phase::Cancel) => (None, Tip::Away),
        };
        self.tip = tip;
        let Some(sent) = sent else {
            return Ok(());
        };
        let mut contact = stroke(place, phase, pen);
        contact.Anonymous.penInfo.pointerInfo.pointerFlags = sent;
        self.device.send(&[contact])
    }

    pub(super) fn keep(&mut self) -> Result<(), TouchError> {
        match self.tip {
            Tip::Away => Ok(()),
            Tip::Near(place, pen) => self.device.send(&[stroke(place, Phase::Hover, pen)]),
            Tip::Down(place, pen) => self.device.send(&[stroke(place, Phase::Move, pen)]),
        }
    }
}
