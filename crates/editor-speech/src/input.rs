#[cfg(any(windows, target_vendor = "apple"))]
mod cpal;
#[cfg(all(unix, not(target_vendor = "apple")))]
mod pulse;
mod recovery;

#[cfg(any(windows, target_vendor = "apple"))]
use self::cpal as platform;
#[cfg(all(unix, not(target_vendor = "apple")))]
use self::pulse as platform;
#[cfg(any(windows, target_vendor = "apple"))]
pub use platform::ends_recording;
pub(crate) use platform::record;
pub use platform::{CaptureError, ListError, devices};
pub(crate) use recovery::{Interruption, supervise, until_interrupted};
pub use recovery::{Microphone, Recovery};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Input {
    #[default]
    System,
    Device(DeviceId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceId(String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
}

impl Input {
    #[must_use]
    pub fn from_setting(value: Option<&str>) -> Self {
        match value {
            Some(id) if !id.is_empty() => Self::Device(DeviceId(id.to_owned())),
            Some(_) | None => Self::System,
        }
    }

    #[must_use]
    pub fn setting(&self) -> &str {
        match self {
            Self::System => "",
            Self::Device(id) => &id.0,
        }
    }
}

pub struct Resampler {
    sample_rate: std::num::NonZeroU32,
    phase: u32,
    total: f64,
    pending: Vec<f32>,
}

impl Resampler {
    #[must_use]
    pub fn new(sample_rate: std::num::NonZeroU32) -> Self {
        Self {
            sample_rate,
            phase: 0,
            total: 0.0,
            pending: Vec::with_capacity(320),
        }
    }

    pub fn push(&mut self, sample: f32, mut output: impl FnMut(&[f32])) {
        let sample = if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let mut remaining = 16_000;
        let rate = self.sample_rate.get();
        while remaining != 0 {
            let weight = remaining.min(rate - self.phase);
            self.total = f64::from(sample).mul_add(f64::from(weight), self.total);
            self.phase += weight;
            remaining -= weight;
            if self.phase == rate {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "the average of normalized PCM samples fits in f32"
                )]
                let value = (self.total / f64::from(rate)) as f32;
                self.pending.push(value);
                self.phase = 0;
                self.total = 0.0;
                if self.pending.len() == 320 {
                    output(&self.pending);
                    self.pending.clear();
                }
            }
        }
    }
}

impl std::fmt::Debug for Resampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resampler")
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}
