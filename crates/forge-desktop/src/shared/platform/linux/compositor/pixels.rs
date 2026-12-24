use super::layout::Turn;
use crate::frame::{CaptureError, Size, Surface};
use artisan_api::desktop::shared::Extent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coding {
    Bgrx,
    Rgbx,
    Bgrx10,
    Rgbx10,
    Bgr,
    Rgb,
}

impl Coding {
    pub(crate) const fn stride(self, width: u32) -> u32 {
        match self {
            Self::Bgrx | Self::Rgbx | Self::Bgrx10 | Self::Rgbx10 => width * 4,
            Self::Bgr | Self::Rgb => (width * 3).next_multiple_of(4),
        }
    }

    const fn width(self) -> usize {
        match self {
            Self::Bgrx | Self::Rgbx | Self::Bgrx10 | Self::Rgbx10 => 4,
            Self::Bgr | Self::Rgb => 3,
        }
    }

    fn decode(self, pixel: &[u8]) -> [u8; 4] {
        let ten = || {
            let word = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
            let top = |shift: u32| ((word >> (shift + 2)) & 0xff) as u8;
            (top(0), top(10), top(20))
        };
        match self {
            Self::Bgrx | Self::Bgr => [pixel[0], pixel[1], pixel[2], 0xff],
            Self::Rgbx | Self::Rgb => [pixel[2], pixel[1], pixel[0], 0xff],
            Self::Bgrx10 => {
                let (low, middle, high) = ten();
                [low, middle, high, 0xff]
            }
            Self::Rgbx10 => {
                let (low, middle, high) = ten();
                [high, middle, low, 0xff]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Raster {
    pub extent: Extent,
    pub stride: u32,
    pub coding: Coding,
    pub bottom_up: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum RasterError {
    #[error("the captured buffer holds {actual} bytes, fewer than the {expected} its layout needs")]
    Short { expected: usize, actual: usize },
    #[error("the captured picture does not fit a desktop frame")]
    Frame(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl From<CaptureError> for RasterError {
    fn from(error: CaptureError) -> Self {
        Self::Frame(Box::new(error))
    }
}

impl Raster {
    pub(crate) const fn bytes(self) -> usize {
        self.stride as usize * self.extent.height as usize
    }

    fn check(self, raw: &[u8]) -> Result<(), RasterError> {
        let row = self.extent.width as usize * self.coding.width();
        let expected = (self.stride as usize)
            .max(row)
            .saturating_mul(self.extent.height.saturating_sub(1) as usize)
            .saturating_add(row);
        if raw.len() < expected || (self.stride as usize) < row {
            return Err(RasterError::Short {
                expected,
                actual: raw.len(),
            });
        }
        Ok(())
    }

    fn row(self, raw: &[u8], y: u32) -> &[u8] {
        let line = if self.bottom_up {
            self.extent.height - 1 - y
        } else {
            y
        };
        let start = line as usize * self.stride as usize;
        &raw[start..start + self.extent.width as usize * self.coding.width()]
    }

    pub(crate) fn upright(self, raw: &[u8], turn: Turn) -> Result<Surface, RasterError> {
        self.check(raw)?;
        let upright = turn.upright(self.extent);
        let size = Size::new(upright.width, upright.height)?;
        let mut pixels = Vec::with_capacity(size.bytes());
        if turn == Turn::default() {
            for y in 0..self.extent.height {
                let row = self.row(raw, y);
                if self.coding == Coding::Bgrx {
                    pixels.extend_from_slice(row);
                } else {
                    for pixel in row.chunks_exact(self.coding.width()) {
                        pixels.extend_from_slice(&self.coding.decode(pixel));
                    }
                }
            }
        } else {
            let (right, bottom) = (upright.width - 1, upright.height - 1);
            for y in 0..upright.height {
                for x in 0..upright.width {
                    let (column, line) = match (turn.mirrored, turn.quarters) {
                        (false, 0) => (x, y),
                        (false, 1) => (y, right - x),
                        (false, 2) => (right - x, bottom - y),
                        (false, _) => (bottom - y, x),
                        (true, 0) => (right - x, y),
                        (true, 1) => (y, x),
                        (true, 2) => (x, bottom - y),
                        (true, _) => (bottom - y, right - x),
                    };
                    let start = column as usize * self.coding.width();
                    let pixel = &self.row(raw, line)[start..start + self.coding.width()];
                    pixels.extend_from_slice(&self.coding.decode(pixel));
                }
            }
        }
        Ok(Surface::new(size, pixels)?)
    }
}

pub(crate) fn straight(premultiplied: [u8; 4]) -> [u8; 4] {
    let [red, green, blue, alpha] = premultiplied;
    if alpha == 0 {
        return [0; 4];
    }
    let divide = |channel: u8| {
        u8::try_from((u32::from(channel) * 255 / u32::from(alpha)).min(255))
            .expect("invariant: the channel was limited to a byte")
    };
    [divide(red), divide(green), divide(blue), alpha]
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/compositor/pixels.rs"]
mod tests;
