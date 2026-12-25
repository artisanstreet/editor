use rustix::{
    fs::{Mode, OFlags, open},
    ioctl::{IntegerSetter, NoArg, Opcode, Setter, ioctl, opcode},
};
use std::{ffi::c_int, os::fd::OwnedFd};

pub(super) const SYN: u16 = 0;
pub(super) const KEY: u16 = 1;
pub(super) const REL: u16 = 2;
pub(super) const ABS: u16 = 3;
pub(super) const LED: u16 = 0x11;
pub(super) const CAPS_LOCK: u16 = 1;
const EVENT: usize = 24;

const CREATE: Opcode = opcode::none(b'U', 1);
const SETUP: Opcode = opcode::write::<Setup>(b'U', 3);
const ABS_SETUP: Opcode = opcode::write::<AbsSetup>(b'U', 4);
const SET_EVENT: Opcode = opcode::write::<c_int>(b'U', 100);
const SET_KEY: Opcode = opcode::write::<c_int>(b'U', 101);
const SET_REL: Opcode = opcode::write::<c_int>(b'U', 102);
const SET_LED: Opcode = opcode::write::<c_int>(b'U', 105);
const SET_PROPERTY: Opcode = opcode::write::<c_int>(b'U', 110);

#[repr(C)]
struct Setup {
    bus: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    effects: u32,
}

#[repr(C)]
struct AbsSetup {
    code: u16,
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Axis {
    pub(super) code: u16,
    pub(super) minimum: i32,
    pub(super) maximum: i32,
    pub(super) resolution: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::platform::linux::device) struct Event {
    pub(in crate::platform::linux::device) kind: u16,
    pub(in crate::platform::linux::device) code: u16,
    pub(in crate::platform::linux::device) value: i32,
}

#[derive(Debug, Default)]
pub(super) struct Description {
    pub(super) name: &'static str,
    pub(super) product: u16,
    pub(super) keys: Vec<u16>,
    pub(super) relative: Vec<u16>,
    pub(super) axes: Vec<Axis>,
    pub(super) lights: Vec<u16>,
    pub(super) properties: Vec<u16>,
}

#[derive(Debug)]
pub(super) struct Device {
    file: OwnedFd,
}

fn encode(event: Event) -> [u8; EVENT] {
    let mut bytes = [0; EVENT];
    bytes[16..18].copy_from_slice(&event.kind.to_ne_bytes());
    bytes[18..20].copy_from_slice(&event.code.to_ne_bytes());
    bytes[20..24].copy_from_slice(&event.value.to_ne_bytes());
    bytes
}

pub(in crate::platform::linux::device) fn decode(bytes: &[u8]) -> Vec<Event> {
    bytes
        .as_chunks::<EVENT>()
        .0
        .iter()
        .map(|chunk| {
            let half = |at| u16::from_ne_bytes([chunk[at], chunk[at + 1]]);
            Event {
                kind: half(16),
                code: half(18),
                value: i32::from_ne_bytes([chunk[20], chunk[21], chunk[22], chunk[23]]),
            }
        })
        .collect()
}

impl Device {
    pub(super) fn create(description: &Description) -> Result<Self, rustix::io::Errno> {
        let file = open(
            "/dev/uinput",
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )?;
        let kinds = [
            (KEY, description.keys.is_empty()),
            (REL, description.relative.is_empty()),
            (ABS, description.axes.is_empty()),
            (LED, description.lights.is_empty()),
        ];
        for (kind, _) in kinds.iter().filter(|(_, empty)| !empty) {
            unsafe {
                ioctl(
                    &file,
                    IntegerSetter::<SET_EVENT>::new_usize(usize::from(*kind)),
                )
            }?;
        }
        for key in &description.keys {
            unsafe {
                ioctl(
                    &file,
                    IntegerSetter::<SET_KEY>::new_usize(usize::from(*key)),
                )
            }?;
        }
        for axis in &description.relative {
            unsafe {
                ioctl(
                    &file,
                    IntegerSetter::<SET_REL>::new_usize(usize::from(*axis)),
                )
            }?;
        }
        for light in &description.lights {
            unsafe {
                ioctl(
                    &file,
                    IntegerSetter::<SET_LED>::new_usize(usize::from(*light)),
                )
            }?;
        }
        for property in &description.properties {
            let property = usize::from(*property);
            unsafe { ioctl(&file, IntegerSetter::<SET_PROPERTY>::new_usize(property)) }?;
        }
        for axis in &description.axes {
            let setup = AbsSetup {
                code: axis.code,
                value: 0,
                minimum: axis.minimum,
                maximum: axis.maximum,
                fuzz: 0,
                flat: 0,
                resolution: axis.resolution,
            };
            unsafe { ioctl(&file, Setter::<ABS_SETUP, AbsSetup>::new(setup)) }?;
        }
        let mut name = [0; 80];
        name[..description.name.len()].copy_from_slice(description.name.as_bytes());
        let setup = Setup {
            bus: 0x06,
            vendor: 0x4153,
            product: description.product,
            version: 1,
            name,
            effects: 0,
        };
        unsafe { ioctl(&file, Setter::<SETUP, Setup>::new(setup)) }?;
        unsafe { ioctl(&file, NoArg::<CREATE>::new()) }?;
        Ok(Self { file })
    }

    pub(super) fn emit(&self, events: &[Event]) -> Result<(), rustix::io::Errno> {
        let end = Event {
            kind: SYN,
            code: 0,
            value: 0,
        };
        let bytes: Vec<u8> = events
            .iter()
            .chain([&end])
            .flat_map(|event| encode(*event))
            .collect();
        rustix::io::retry_on_intr(|| rustix::io::write(&self.file, &bytes)).map(|_| ())
    }

    pub(super) fn heard(&self) -> Result<Vec<Event>, rustix::io::Errno> {
        let mut bytes = [0; EVENT * 32];
        match rustix::io::retry_on_intr(|| rustix::io::read(&self.file, &mut bytes)) {
            Ok(length) => Ok(decode(&bytes[..length])),
            Err(rustix::io::Errno::AGAIN) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }
}
