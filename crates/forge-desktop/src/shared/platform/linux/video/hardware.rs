use super::{
    Shape,
    headers::{Header, Kind, Profile, level, picture, sequence, slice},
    yuv::Planes,
};
use std::{ffi::c_void, ptr::NonNull};

#[repr(C)]
#[derive(Clone, Copy)]
struct RawFailure {
    step: i32,
    status: i32,
}

#[repr(C)]
struct RawShape {
    width: u32,
    height: u32,
    rate: u32,
    level: u32,
}

#[repr(C)]
struct RawHeader {
    bytes: *const u8,
    length: u32,
    bits: u32,
}

#[repr(C)]
struct RawOrder {
    key: i32,
    frame: u16,
    previous: u16,
    order: u16,
    previous_order: u16,
    number: u16,
    sequence: RawHeader,
    picture: RawHeader,
    slice: RawHeader,
}

#[repr(C)]
struct RawPlanes {
    luma: *const u8,
    blue: *const u8,
    red: *const u8,
}

#[repr(C)]
struct RawEncoder {
    private: [u8; 0],
}

unsafe extern "C" {
    fn artisan_encoder_open(
        shape: *const RawShape,
        opened: *mut *mut RawEncoder,
        profile: *mut i32,
    ) -> RawFailure;
    fn artisan_encoder_encode(
        encoder: *mut RawEncoder,
        planes: *const RawPlanes,
        order: *const RawOrder,
        take: extern "C" fn(*mut c_void, *const u8, usize),
        into: *mut c_void,
    ) -> RawFailure;
    fn artisan_encoder_close(encoder: *mut RawEncoder);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum HardwareError {
    #[error("the VA-API library is not installed")]
    Library,
    #[error("no graphics card opened for video (status {status:#x})")]
    Device { status: i32 },
    #[error("the graphics card does not encode H.264 of this size (status {status:#x})")]
    Profile { status: i32 },
    #[error("{step} (status {status:#x})")]
    Step { step: &'static str, status: i32 },
    #[error("the graphics card returned nothing for a picture")]
    Nothing,
}

impl HardwareError {
    pub(super) const fn lasting(self) -> bool {
        match self {
            Self::Library | Self::Device { .. } => true,
            Self::Profile { .. } | Self::Step { .. } | Self::Nothing => false,
        }
    }
}

const fn check(failure: RawFailure) -> Result<(), HardwareError> {
    let RawFailure { step, status } = failure;
    let step = match step {
        0 => return Ok(()),
        1 => return Err(HardwareError::Library),
        2 => return Err(HardwareError::Device { status }),
        3 => return Err(HardwareError::Profile { status }),
        4 => "configure the video encoder",
        5 => "reserve pictures for the video encoder",
        6 => "start the video encoder",
        7 => "hand a picture to the video encoder",
        8 => "describe a picture to the video encoder",
        9 => "encode a picture",
        10 => "read an encoded picture",
        step => unreachable!("invariant: the encoder bridge reports steps 0 to 10, got {step}"),
    };
    Err(HardwareError::Step { step, status })
}

#[derive(Debug)]
pub(super) struct Encoder {
    raw: NonNull<RawEncoder>,
    profile: Profile,
    sequence: Header,
    picture: Header,
    last: Kind,
    keys: u16,
}

unsafe impl Send for Encoder {}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { artisan_encoder_close(self.raw.as_ptr()) };
    }
}

extern "C" fn take(into: *mut c_void, bytes: *const u8, length: usize) {
    let into = unsafe { &mut *into.cast::<Vec<u8>>() };
    into.extend_from_slice(unsafe { std::slice::from_raw_parts(bytes, length) });
}

fn described(header: &Header) -> RawHeader {
    RawHeader {
        bytes: header.bytes.as_ptr(),
        length: u32::try_from(header.bytes.len()).expect("invariant: a header is short"),
        bits: header.bits,
    }
}

impl Encoder {
    pub(super) fn open(shape: Shape) -> Result<Self, HardwareError> {
        let described = RawShape {
            width: shape.width,
            height: shape.height,
            rate: shape.rate,
            level: level(shape),
        };
        let mut opened = std::ptr::null_mut();
        let mut profile = 0;
        check(unsafe {
            artisan_encoder_open(&raw const described, &raw mut opened, &raw mut profile)
        })?;
        let profile = match profile {
            0 => Profile::High,
            1 => Profile::Main,
            _ => Profile::Baseline,
        };
        let raw = NonNull::new(opened).expect("invariant: an opened encoder has an address");
        tracing::info!(?profile, ?shape, "encode video on the graphics card");
        Ok(Self {
            raw,
            profile,
            sequence: sequence(shape, profile),
            picture: picture(profile),
            last: Kind::Key { number: 0 },
            keys: 0,
        })
    }

    pub(super) fn encode(&mut self, planes: &Planes, key: bool) -> Result<Vec<u8>, HardwareError> {
        let kind = match self.last {
            _ if key || self.keys == 0 => {
                self.keys = self.keys.wrapping_add(1).max(1);
                Kind::Key {
                    number: self.keys % 2,
                }
            }
            Kind::Key { .. } => Kind::Delta { frame: 1 },
            Kind::Delta { frame } => Kind::Delta {
                frame: frame.wrapping_add(1),
            },
        };
        let slice = slice(kind, self.profile);
        let order = RawOrder {
            key: i32::from(matches!(kind, Kind::Key { .. })),
            frame: kind.frame(),
            previous: self.last.frame(),
            order: kind.order(),
            previous_order: self.last.order(),
            number: match kind {
                Kind::Key { number } => number,
                Kind::Delta { .. } => 0,
            },
            sequence: described(&self.sequence),
            picture: described(&self.picture),
            slice: described(&slice),
        };
        let given = RawPlanes {
            luma: planes.luma.as_ptr(),
            blue: planes.blue.as_ptr(),
            red: planes.red.as_ptr(),
        };
        let mut bytes: Vec<u8> = Vec::new();
        check(unsafe {
            artisan_encoder_encode(
                self.raw.as_ptr(),
                &raw const given,
                &raw const order,
                take,
                (&raw mut bytes).cast(),
            )
        })?;
        if bytes.is_empty() {
            return Err(HardwareError::Nothing);
        }
        self.last = kind;
        Ok(bytes)
    }
}
