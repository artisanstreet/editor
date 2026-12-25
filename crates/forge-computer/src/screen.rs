use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, codecs::jpeg::JpegEncoder, imageops::FilterType};
use serde::{Deserialize, Serialize};

const LONG_EDGE: u32 = 1456;
const QUALITY: u8 = 85;
const ENLARGE: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    pub(crate) fn centre(self) -> Point {
        Point {
            x: self.width.mul_add(0.5, self.x),
            y: self.height.mul_add(0.5, self.y),
        }
    }

    pub(crate) const fn seen(self) -> bool {
        self.width >= 1.0 && self.height >= 1.0
    }

    pub(crate) fn holds(self, spot: Point) -> bool {
        (self.x..self.x + self.width).contains(&spot.x)
            && (self.y..self.y + self.height).contains(&spot.y)
    }

    fn within(self, width: f64, height: f64) -> Option<Self> {
        let (left, top) = (self.x.clamp(0.0, width), self.y.clamp(0.0, height));
        let (right, bottom) = (
            (self.x + self.width).clamp(0.0, width),
            (self.y + self.height).clamp(0.0, height),
        );
        let area = Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        (area.width >= 1.0 && area.height >= 1.0).then_some(area)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    shown: Area,
    scale: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    pub data: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum PictureError {
    #[error("decode a picture of the desktop")]
    Base64(#[from] base64::DecodeError),
    #[error("read a picture of the desktop")]
    Decode(#[source] image::ImageError),
    #[error("write a picture of the desktop")]
    Encode(#[source] image::ImageError),
    #[error("the area is outside the picture")]
    Outside,
}

impl Frame {
    pub(crate) fn whole(width: u32, height: u32) -> Self {
        let whole = Area {
            x: 0.0,
            y: 0.0,
            width: f64::from(width),
            height: f64::from(height),
        };
        Self::fit(whole)
    }

    fn fit(shown: Area) -> Self {
        let scale = (f64::from(LONG_EDGE) / shown.width.max(shown.height)).min(
            if shown.width.max(shown.height) * ENLARGE <= f64::from(LONG_EDGE) {
                ENLARGE
            } else {
                1.0
            },
        );
        Self { shown, scale }
    }

    fn size(self) -> (f64, f64) {
        (
            self.shown.width * self.scale,
            self.shown.height * self.scale,
        )
    }

    pub(crate) fn native(self, at: Point) -> Option<Point> {
        let (width, height) = self.size();
        ((0.0..width).contains(&at.x) && (0.0..height).contains(&at.y)).then_some(Point {
            x: at.x / self.scale + self.shown.x,
            y: at.y / self.scale + self.shown.y,
        })
    }

    pub(crate) fn enlarge(self, area: Area) -> Option<Self> {
        let (width, height) = self.size();
        area.within(width, height).map(|area| {
            Self::fit(Area {
                x: area.x / self.scale + self.shown.x,
                y: area.y / self.scale + self.shown.y,
                width: area.width / self.scale,
                height: area.height / self.scale,
            })
        })
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a size inside a decoded image fits u32 and is not negative"
)]
fn pixels(length: f64) -> u32 {
    length.round().max(0.0) as u32
}

pub(crate) fn decode(base64: &str) -> Result<DynamicImage, PictureError> {
    let bytes = STANDARD.decode(base64)?;
    image::load_from_memory_with_format(&bytes, ImageFormat::Png).map_err(PictureError::Decode)
}

pub(crate) fn show(
    image: &DynamicImage,
    area: Option<(Frame, Area)>,
) -> Result<(Frame, Picture), PictureError> {
    let frame = match area {
        None => Frame::whole(image.width(), image.height()),
        Some((last, area)) => last.enlarge(area).ok_or(PictureError::Outside)?,
    };
    let Area {
        x,
        y,
        width,
        height,
    } = frame.shown;
    let cut = image.crop_imm(pixels(x), pixels(y), pixels(width), pixels(height));
    if cut.width() == 0 || cut.height() == 0 {
        return Err(PictureError::Outside);
    }
    let (width, height) = frame.size();
    let (width, height) = (pixels(width).max(1), pixels(height).max(1));
    let sized = if (cut.width(), cut.height()) == (width, height) {
        cut
    } else {
        cut.resize_exact(width, height, FilterType::CatmullRom)
    };
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, QUALITY)
        .encode_image(&sized.into_rgb8())
        .map_err(PictureError::Encode)?;
    Ok((
        frame,
        Picture {
            data: STANDARD.encode(bytes),
            width,
            height,
        },
    ))
}

#[cfg(test)]
#[path = "../tests/screen.rs"]
mod tests;
