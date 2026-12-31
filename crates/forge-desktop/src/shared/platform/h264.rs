#[cfg(windows)]
#[path = "windows/video/foundation.rs"]
mod foundation;
#[cfg(windows)]
#[path = "windows/video/hardware.rs"]
mod hardware;
#[cfg(target_os = "linux")]
#[expect(
    unsafe_code,
    reason = "hardware encoding goes through the VA-API of the graphics driver"
)]
#[path = "linux/video/hardware.rs"]
mod hardware;
#[cfg(target_os = "linux")]
#[path = "linux/video/headers.rs"]
mod headers;
#[path = "linux/video/software.rs"]
mod software;
#[path = "linux/video/yuv.rs"]
mod yuv;

use crate::shared::platform::{Image, Video};
use artisan_api::desktop::shared::{CaptureFailure, VideoCodec};
use hardware::HardwareError;
use software::SoftwareError;
#[cfg(target_os = "linux")]
use std::sync::OnceLock;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
use yuv::Planes;

const MEGABIT: u32 = 1_000_000;
const SLOWEST: u32 = MEGABIT / 4;
const FASTEST: u32 = 80 * MEGABIT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    width: u32,
    height: u32,
    rate: u32,
}

impl Shape {
    fn new(size: (u32, u32), mbps: Option<u32>) -> Self {
        let (width, height) = size;
        let rate = mbps.map_or_else(
            || {
                width
                    .saturating_mul(height)
                    .saturating_mul(6)
                    .clamp(2 * MEGABIT, FASTEST)
            },
            |mbps| (mbps.saturating_mul(MEGABIT) / 10 * 9).clamp(SLOWEST, FASTEST),
        );
        Self {
            width: width.next_multiple_of(2),
            height: height.next_multiple_of(2),
            rate,
        }
    }

    const fn serves(self, wanted: Self) -> bool {
        self.width == wanted.width
            && self.height == wanted.height
            && self.rate.abs_diff(wanted.rate) <= self.rate / 5
    }
}

#[derive(Debug, thiserror::Error)]
enum EncodeError {
    #[error("encode on the graphics card")]
    Hardware(#[from] HardwareError),
    #[error("encode on the processor")]
    Software(#[from] SoftwareError),
}

#[derive(Debug)]
enum Machine {
    #[cfg(target_os = "linux")]
    Hardware(hardware::Encoder),
    #[cfg(windows)]
    Hardware(Box<hardware::Encoder>),
    Software(Box<software::Encoder>),
}

#[cfg(windows)]
static WITHOUT_HARDWARE: AtomicBool = AtomicBool::new(false);

impl Machine {
    #[cfg(windows)]
    fn start(shape: Shape) -> Result<Self, EncodeError> {
        if !WITHOUT_HARDWARE.load(Ordering::Relaxed) {
            match hardware::Encoder::open(shape) {
                Ok(encoder) => return Ok(Self::Hardware(Box::new(encoder))),
                Err(error) => {
                    tracing::info!(error = %diagnostics::chain(&error), "encode video on the processor");
                    if error.lasting() {
                        WITHOUT_HARDWARE.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        Ok(Self::Software(Box::new(software::Encoder::open(shape)?)))
    }

    #[cfg(target_os = "linux")]
    fn start(shape: Shape) -> Result<Self, EncodeError> {
        static WITHOUT_HARDWARE: OnceLock<()> = OnceLock::new();
        if WITHOUT_HARDWARE.get().is_none() {
            match hardware::Encoder::open(shape) {
                Ok(encoder) => return Ok(Self::Hardware(encoder)),
                Err(error) => {
                    tracing::info!(error = %diagnostics::chain(&error), "encode video on the processor");
                    if error.lasting() {
                        WITHOUT_HARDWARE.get_or_init(|| ());
                    }
                }
            }
        }
        Ok(Self::Software(Box::new(software::Encoder::open(shape)?)))
    }

    fn encode(&mut self, planes: &Planes, key: bool) -> Result<Vec<u8>, EncodeError> {
        Ok(match self {
            Self::Hardware(encoder) => encoder.encode(planes, key)?,
            Self::Software(encoder) => encoder.encode(planes, key)?,
        })
    }
}

#[derive(Debug, Default)]
pub struct Encoder {
    running: Option<(Shape, Machine)>,
    planes: Planes,
}

impl Encoder {
    fn frame(
        &mut self,
        image: &Image,
        key: bool,
        mbps: Option<u32>,
    ) -> Result<Vec<u8>, EncodeError> {
        let size = image.0.size().dimensions();
        let wanted = Shape::new(size, mbps);
        self.planes.fill(size, image.0.bytes());
        if let Some((shape, machine)) = &mut self.running
            && shape.serves(wanted)
        {
            match machine.encode(&self.planes, key) {
                Err(error @ EncodeError::Hardware(_)) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "restart the video encoder");
                }
                result => return result,
            }
        }
        #[cfg(windows)]
        {
            self.running = None;
        }
        let mut machine = Machine::start(wanted)?;
        let encoded = match machine.encode(&self.planes, true) {
            Err(error @ EncodeError::Hardware(_)) => {
                tracing::warn!(error = %diagnostics::chain(&error), "leave video to the processor");
                #[cfg(windows)]
                WITHOUT_HARDWARE.store(true, Ordering::Relaxed);
                machine = Machine::Software(Box::new(software::Encoder::open(wanted)?));
                machine.encode(&self.planes, true)?
            }
            result => result?,
        };
        self.running = Some((wanted, machine));
        Ok(encoded)
    }
}

impl Video for Encoder {
    fn codecs(&self) -> &[VideoCodec] {
        &[VideoCodec::H264]
    }

    fn encode(
        &mut self,
        codec: VideoCodec,
        image: &Image,
        key: bool,
        mbps: Option<u32>,
    ) -> Result<Vec<u8>, CaptureFailure> {
        match codec {
            VideoCodec::H264 => self.frame(image, key, mbps).map_err(|error| {
                tracing::warn!(error = %diagnostics::chain(&error), "encode the desktop as video");
                self.running = None;
                CaptureFailure::Failed
            }),
            VideoCodec::Hevc | VideoCodec::Av1 => {
                unreachable!("invariant: only offered codecs are used, not {codec:?}")
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "../../../tests/shared/platform/linux/video.rs"]
mod tests;
#[cfg(all(test, windows))]
#[path = "../../../tests/shared/platform/windows/video.rs"]
mod tests;
