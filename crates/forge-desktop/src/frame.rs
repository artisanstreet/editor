#[cfg(any(feature = "platform", test))]
use artisan_api::desktop::shared::TileCodec;
use artisan_api::desktop::{CopyRows, Quality};
#[cfg(any(windows, target_os = "linux", test))]
use artisan_api::desktop::{Frame, Tile};
#[cfg(any(windows, target_os = "linux", test))]
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::{
        jpeg::JpegEncoder,
        png::{CompressionType, FilterType, PngEncoder},
    },
};
use std::sync::Arc;

const TILE: u32 = 256;
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CaptureError {
    #[error("unsupported desktop resolution {width} × {height}")]
    Resolution { width: u32, height: u32 },
    #[error("expected {expected} bytes in the captured frame, received {actual}")]
    Length { expected: usize, actual: usize },
    #[error("encode desktop tile at ({x}, {y})")]
    Encoding {
        x: u32,
        y: u32,
        #[source]
        source: image::ImageError,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Size {
    width: u32,
    height: u32,
}

impl Size {
    pub(crate) fn new(width: u32, height: u32) -> Result<Self, CaptureError> {
        if !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || width * height > 33_554_432
        {
            return Err(CaptureError::Resolution { width, height });
        }
        Ok(Self { width, height })
    }

    pub(crate) const fn dimensions(self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) const fn bytes(self) -> usize {
        (self.width * self.height * 4) as usize
    }

    #[cfg(any(windows, target_os = "linux", test))]
    pub(crate) const fn empty_frame(self, clipboard: Option<String>) -> Frame {
        Frame {
            width: self.width,
            height: self.height,
            tiles: Vec::new(),
            copies: Vec::new(),
            clipboard,
        }
    }

    const fn tile_count(self) -> usize {
        (self.width.div_ceil(TILE) * self.height.div_ceil(TILE)) as usize
    }

    fn region(self, index: usize) -> Region {
        let columns = self.width.div_ceil(TILE);
        let index = u32::try_from(index).expect("invariant: tile index fits the viewer's texture");
        let x = index % columns * TILE;
        let y = index / columns * TILE;
        Region {
            x,
            y,
            width: (self.width - x).min(TILE),
            height: (self.height - y).min(TILE),
        }
    }
}

pub(crate) struct Surface {
    size: Size,
    bgrx: Vec<u8>,
}

impl Surface {
    pub(crate) fn new(size: Size, bgrx: Vec<u8>) -> Result<Self, CaptureError> {
        if size.bytes() != bgrx.len() {
            return Err(CaptureError::Length {
                expected: size.bytes(),
                actual: bgrx.len(),
            });
        }
        Ok(Self { size, bgrx })
    }

    #[cfg(any(feature = "platform", target_os = "linux", test))]
    pub(crate) const fn size(&self) -> Size {
        self.size
    }

    #[cfg(all(target_os = "macos", feature = "platform"))]
    pub(crate) fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bgrx
    }

    #[cfg(all(
        any(windows, target_os = "linux", target_os = "macos"),
        feature = "platform"
    ))]
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bgrx
    }

    fn row(&self, region: Region, row: u32) -> &[u8] {
        let offset = ((row * self.size.width + region.x) * 4) as usize;
        &self.bgrx[offset..offset + region.width as usize * 4]
    }
}

#[derive(Clone, Copy)]
struct Region {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sent {
    Missing,
    Preview,
    Exact,
}

enum Action {
    Skip,
    Rows(u32),
    Image { jpeg: Option<u8>, pending: Sent },
}

impl Region {
    fn matches(self, now: &Surface, prior: &Surface, source: u32) -> bool {
        (0..self.height).all(|y| now.row(self, self.y + y) == prior.row(self, source + y))
    }

    fn shifted(self, now: &Surface, prior: &Surface) -> Option<u32> {
        let first = self.y.saturating_sub(128);
        let last = (self.y + 128).min(now.size.height - self.height);
        let changed =
            (0..self.height).find(|&y| now.row(self, self.y + y) != prior.row(self, self.y + y))?;
        let sample = now.row(self, self.y + changed);
        (first..=last).find(|&source| {
            source != self.y
                && prior.row(self, source + changed) == sample
                && self.matches(now, prior, source)
        })
    }

    fn encode(
        self,
        now: &Surface,
        quality: Option<u8>,
        rgb: &mut Vec<u8>,
    ) -> Result<Painted, CaptureError> {
        rgb.clear();
        for y in self.y..self.y + self.height {
            for pixel in now.row(self, y).as_chunks::<4>().0 {
                rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
        }
        let mut bytes = Vec::new();
        let color = ExtendedColorType::Rgb8;
        match quality {
            Some(level) => JpegEncoder::new_with_quality(&mut bytes, level).write_image(
                rgb,
                self.width,
                self.height,
                color,
            ),
            None => {
                PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Sub)
                    .write_image(rgb, self.width, self.height, color)
            }
        }
        .map_err(|source| CaptureError::Encoding {
            x: self.x,
            y: self.y,
            source,
        })?;
        Ok(Painted {
            x: self.x,
            y: self.y,
            #[cfg(any(feature = "platform", test))]
            codec: match quality {
                Some(_) => TileCodec::Jpeg,
                None => TileCodec::Png,
            },
            bytes,
        })
    }
}

pub(crate) struct Painted {
    pub(crate) x: u32,
    pub(crate) y: u32,
    #[cfg(any(feature = "platform", test))]
    pub(crate) codec: TileCodec,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct Patch {
    pub(crate) copies: Vec<CopyRows>,
    pub(crate) tiles: Vec<Painted>,
}

#[cfg(any(feature = "platform", test))]
impl Patch {
    pub(crate) const fn is_empty(&self) -> bool {
        self.copies.is_empty() && self.tiles.is_empty()
    }
}

#[derive(Default)]
pub(crate) struct Encoder {
    previous: Option<Arc<Surface>>,
    sent: Vec<Sent>,
    next: usize,
    rgb: Vec<u8>,
}

impl Encoder {
    #[cfg(any(windows, target_os = "linux", test))]
    pub(crate) fn frame(
        &mut self,
        now: Arc<Surface>,
        quality: Quality,
        mbps: Option<u32>,
        clipboard: Option<String>,
    ) -> Result<Frame, CaptureError> {
        let size = now.size;
        let patch = self.patch(now, quality, mbps)?;
        Ok(Frame {
            copies: patch.copies,
            tiles: patch
                .tiles
                .into_iter()
                .map(|tile| Tile {
                    x: tile.x,
                    y: tile.y,
                    pixels: STANDARD.encode(tile.bytes),
                })
                .collect(),
            ..size.empty_frame(clipboard)
        })
    }

    pub(crate) fn patch(
        &mut self,
        now: Arc<Surface>,
        quality: Quality,
        mbps: Option<u32>,
    ) -> Result<Patch, CaptureError> {
        let allowance = mbps.map_or(MAX_BYTES, |rate| {
            (rate as usize)
                .saturating_mul(31_250)
                .clamp(256 * 1024, MAX_BYTES)
        });
        self.encode(now, quality, allowance)
    }

    fn encode(
        &mut self,
        now: Arc<Surface>,
        quality: Quality,
        allowance: usize,
    ) -> Result<Patch, CaptureError> {
        let mut frame = Patch::default();
        let count = now.size.tile_count();
        if self
            .previous
            .as_ref()
            .is_none_or(|prior| prior.size != now.size)
        {
            self.sent = vec![Sent::Missing; count];
            self.next = 0;
        }
        let same = self
            .previous
            .as_ref()
            .is_some_and(|prior| Arc::ptr_eq(&now, prior));
        let exact = self.sent.iter().all(|s| *s == Sent::Exact);
        if same && exact {
            return Ok(frame);
        }
        let start = self.next;
        let mut remaining = allowance;
        let mut deferred = None;
        for n in 0..count {
            let index = (start + n) % count;
            let region = now.size.region(index);
            let sent = self.sent[index];
            let action = match &self.previous {
                Some(prior)
                    if sent != Sent::Missing && (same || region.matches(&now, prior, region.y)) =>
                {
                    match sent {
                        Sent::Exact => Action::Skip,
                        Sent::Preview => Action::Image {
                            jpeg: None,
                            pending: Sent::Preview,
                        },
                        Sent::Missing => {
                            unreachable!("a deferred tile has no matching viewer pixels")
                        }
                    }
                }
                prior => match quality {
                    Quality::Balanced => Action::Image {
                        jpeg: Some(87),
                        pending: Sent::Missing,
                    },
                    Quality::Competitive => Action::Image {
                        jpeg: Some(62),
                        pending: Sent::Missing,
                    },
                    Quality::Native | Quality::Clarity => prior
                        .as_ref()
                        .filter(|_| exact)
                        .and_then(|old| region.shifted(&now, old))
                        .map_or(
                            Action::Image {
                                jpeg: None,
                                pending: Sent::Missing,
                            },
                            Action::Rows,
                        ),
                },
            };
            match action {
                Action::Skip => {}
                Action::Rows(source) => frame.copies.push(CopyRows {
                    x: region.x,
                    y: region.y,
                    source,
                    width: region.width,
                    height: region.height,
                }),
                Action::Image { pending, .. } if remaining == 0 => {
                    deferred.get_or_insert(index);
                    self.sent[index] = pending;
                }
                Action::Image { jpeg, pending } => {
                    let tile = region.encode(&now, jpeg, &mut self.rgb)?;
                    if !frame.tiles.is_empty() && tile.bytes.len() > remaining {
                        remaining = 0;
                        deferred.get_or_insert(index);
                        self.sent[index] = pending;
                    } else {
                        remaining = remaining.saturating_sub(tile.bytes.len());
                        frame.tiles.push(tile);
                        self.sent[index] = if jpeg.is_some() {
                            Sent::Preview
                        } else {
                            Sent::Exact
                        };
                    }
                }
            }
        }
        self.next = deferred.unwrap_or(0);
        self.previous = Some(now);
        Ok(frame)
    }
}

#[cfg(test)]
#[path = "../tests/frame.rs"]
mod tests;
