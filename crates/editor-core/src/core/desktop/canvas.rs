use artisan_api::desktop::shared::{CopyRows, Extent};
use image::ImageFormat;
use std::{borrow::Cow, collections::BTreeSet};

const EDGE_LIMIT: u32 = 8192;
const PIXEL_LIMIT: u64 = 33_554_432;
const PATCH_LIMIT: u32 = 32;
const PATCH_EDGE: u32 = 512;
const TILE_LIMIT: u32 = 2048;
const STROKE_LIMIT: usize = 8192;

#[derive(Debug, thiserror::Error)]
pub(super) enum CanvasError {
    #[error("a remote screen of {} by {} pixels cannot be shown", extent.width, extent.height)]
    Extent { extent: Extent },
    #[error("a remote picture has {count} parts")]
    Strokes { count: usize },
    #[error("a remote tile at {x}, {y} leaves the screen")]
    Outside { x: u32, y: u32 },
    #[error("a remote picture scrolls a screen that was never shown")]
    NothingToCopy,
    #[error("decode the remote tile at {x}, {y}")]
    Tile {
        x: u32,
        y: u32,
        #[source]
        source: image::ImageError,
    },
    #[error("a video frame has {bytes} bytes instead of {expected}")]
    Frame { bytes: usize, expected: usize },
}

#[derive(Debug)]
pub struct Strokes<'a> {
    pub extent: Extent,
    pub copies: Vec<CopyRows>,
    pub tiles: Vec<(u32, u32, Cow<'a, [u8]>)>,
}

pub(super) type Placed = ((u32, u32), Patch);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Patch {
    pub extent: Extent,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Tiles,
    Video,
}

pub(super) struct Canvas {
    extent: Extent,
    rgba: Vec<u8>,
    source: Source,
}

#[derive(Clone, Copy)]
struct Area {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Area {
    fn inside(self, extent: Extent) -> Result<Self, CanvasError> {
        let fits = self.width > 0
            && self.height > 0
            && self.x < extent.width
            && self.y < extent.height
            && self.width <= extent.width - self.x
            && self.height <= extent.height - self.y;
        if fits {
            Ok(self)
        } else {
            Err(CanvasError::Outside {
                x: self.x,
                y: self.y,
            })
        }
    }

    fn cells(self, edge: u32) -> impl Iterator<Item = (u32, u32)> {
        let columns = self.x / edge..=(self.x + self.width - 1) / edge;
        let rows = self.y / edge..=(self.y + self.height - 1) / edge;
        rows.flat_map(move |row| {
            columns
                .clone()
                .map(move |column| (column * edge, row * edge))
        })
    }
}

const fn bytes(extent: Extent) -> usize {
    extent.width as usize * extent.height as usize * 4
}

fn check(extent: Extent) -> Result<(), CanvasError> {
    let sides = 1..=EDGE_LIMIT;
    if sides.contains(&extent.width)
        && sides.contains(&extent.height)
        && u64::from(extent.width) * u64::from(extent.height) <= PIXEL_LIMIT
    {
        Ok(())
    } else {
        Err(CanvasError::Extent { extent })
    }
}

fn decode(x: u32, y: u32, encoded: &[u8]) -> Result<image::RgbaImage, CanvasError> {
    let failed = |source| CanvasError::Tile { x, y, source };
    let format = image::guess_format(encoded).map_err(failed)?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        return Err(failed(image::ImageError::Unsupported(
            image::error::UnsupportedError::from_format_and_kind(
                format.into(),
                image::error::UnsupportedErrorKind::Format(format.into()),
            ),
        )));
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(encoded), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(TILE_LIMIT);
    limits.max_image_height = Some(TILE_LIMIT);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode().map_err(failed)?.into_rgba8())
}

impl Canvas {
    pub(super) const fn new() -> Self {
        Self {
            extent: Extent {
                width: 0,
                height: 0,
            },
            rgba: Vec::new(),
            source: Source::Tiles,
        }
    }

    fn row(&self, x: u32, y: u32) -> usize {
        (y as usize * self.extent.width as usize + x as usize) * 4
    }

    pub(super) fn film(&mut self, extent: Extent, rgba: &[u8]) -> Result<(), CanvasError> {
        check(extent)?;
        if rgba.len() != bytes(extent) {
            return Err(CanvasError::Frame {
                bytes: rgba.len(),
                expected: bytes(extent),
            });
        }
        self.extent = extent;
        self.source = Source::Video;
        self.rgba.clear();
        self.rgba.extend_from_slice(rgba);
        Ok(())
    }

    pub(super) fn paint(&mut self, strokes: Strokes<'_>) -> Result<Vec<Placed>, CanvasError> {
        let Strokes {
            extent,
            copies,
            tiles,
        } = strokes;
        check(extent)?;
        let count = copies.len() + tiles.len();
        if count > STROKE_LIMIT {
            return Err(CanvasError::Strokes { count });
        }
        let resized = self.extent != extent;
        if resized && !copies.is_empty() {
            return Err(CanvasError::NothingToCopy);
        }
        let mut changed = Vec::with_capacity(count);
        if resized || self.source == Source::Video {
            changed.push(Area {
                x: 0,
                y: 0,
                width: extent.width,
                height: extent.height,
            });
        }
        if resized {
            self.extent = extent;
            self.rgba = vec![0; bytes(extent)];
        }
        self.source = Source::Tiles;
        self.scroll(copies, &mut changed)?;
        for (x, y, encoded) in tiles {
            let tile = decode(x, y, &encoded)?;
            changed.push(self.stamp(x, y, &tile)?);
        }
        Ok(self.patches(&changed))
    }

    fn scroll(
        &mut self,
        copies: Vec<CopyRows>,
        changed: &mut Vec<Area>,
    ) -> Result<(), CanvasError> {
        if copies.is_empty() {
            return Ok(());
        }
        let previous = self.rgba.clone();
        for copy in copies {
            let area = |y| {
                Area {
                    x: copy.x,
                    y,
                    width: copy.width,
                    height: copy.height,
                }
                .inside(self.extent)
            };
            area(copy.source)?;
            changed.push(area(copy.y)?);
            let length = copy.width as usize * 4;
            for row in 0..copy.height {
                let from = self.row(copy.x, copy.source + row);
                let to = self.row(copy.x, copy.y + row);
                self.rgba[to..to + length].copy_from_slice(&previous[from..from + length]);
            }
        }
        Ok(())
    }

    fn stamp(&mut self, x: u32, y: u32, tile: &image::RgbaImage) -> Result<Area, CanvasError> {
        let area = Area {
            x,
            y,
            width: tile.width(),
            height: tile.height(),
        }
        .inside(self.extent)?;
        let length = tile.width() as usize * 4;
        for (row, pixels) in (y..).zip(tile.as_raw().chunks_exact(length)) {
            let start = self.row(x, row);
            self.rgba[start..start + length].copy_from_slice(pixels);
        }
        Ok(area)
    }

    fn patches(&self, changed: &[Area]) -> Vec<((u32, u32), Patch)> {
        let Extent { width, height } = self.extent;
        let mut edge = PATCH_EDGE;
        while width.div_ceil(edge) * height.div_ceil(edge) > PATCH_LIMIT {
            edge *= 2;
        }
        changed
            .iter()
            .flat_map(|area| area.cells(edge))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|(x, y)| {
                let extent = Extent {
                    width: edge.min(width - x),
                    height: edge.min(height - y),
                };
                let length = extent.width as usize * 4;
                let mut rgba = Vec::with_capacity(bytes(extent));
                for row in y..y + extent.height {
                    let start = self.row(x, row);
                    rgba.extend_from_slice(&self.rgba[start..start + length]);
                }
                ((x, y), Patch { extent, rgba })
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "../../../tests/core/desktop/canvas.rs"]
mod tests;
