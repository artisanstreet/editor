use crate::measure::{exact, narrow, saturate};
use crate::ui::theme::ThemeMode;
use aqua::images::MonochromeImage;
use editor_core::Artwork;
use image::GrayImage;
use std::ops::Range;

const CONTRAST: f32 = 1.5;
const CUT_ABOVE: f32 = 0.9;
const CUT_SOFTNESS: f32 = 0.08;
const FADE: f32 = 0.65;
const FADE_REACH: f32 = 0.7;
const SCREEN_PERIOD: f32 = 4.0;
const SCREEN_ANGLE: f32 = core::f32::consts::FRAC_PI_4;
const LEVELS_LOW: f32 = 0.01;
const LEVELS_HIGH: f32 = 0.99;
const DARK_LIFT: f32 = 9.0;
const LIGHT_DEPTH: f32 = 18.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    luma: GrayImage,
    low: f32,
    high: f32,
}

impl Picture {
    #[must_use]
    pub(crate) fn of(artwork: Artwork) -> Self {
        let luma = image::load_from_memory(crate::ui::artwork::files(artwork).picture)
            .unwrap_or_else(|error| {
                unreachable!("invariant: the bundled {artwork:?} picture decodes: {error}")
            })
            .into_luma8();
        Self::from_luma(luma)
    }

    #[must_use]
    pub fn from_luma(luma: GrayImage) -> Self {
        let mut histogram = [0_usize; 256];
        for pixel in luma.pixels() {
            histogram[usize::from(pixel[0])] += 1;
        }
        let count = pixels(luma.width()) * pixels(luma.height());
        let at = |fraction: f32| {
            let rank = index(fraction, count);
            let mut seen = 0;
            let level = (0..=u8::MAX)
                .find(|&level| {
                    seen += histogram[usize::from(level)];
                    seen > rank
                })
                .expect("invariant: the picture contains a pixel at every selected rank");
            intensity(level)
        };
        Self {
            luma,
            low: at(LEVELS_LOW),
            high: at(LEVELS_HIGH),
        }
    }

    fn mean(&self, columns: &Range<usize>, rows: &Range<usize>) -> f32 {
        let mut total = 0_u64;
        for y in rows.clone() {
            let start = y * pixels(self.luma.width());
            for &value in &self.luma.as_raw()[start + columns.start..start + columns.end] {
                total += u64::from(value);
            }
        }
        let count = u64::try_from(columns.len() * rows.len())
            .expect("invariant: a sampled engraving box fits the source pixel count");
        narrow(crate::measure::ratio(total, 255 * count))
    }

    fn leveled(&self, luma: f32) -> f32 {
        ((luma - self.low) / (self.high - self.low).max(1e-3)).clamp(0.0, 1.0)
    }
}

fn intensity(value: u8) -> f32 {
    f32::from(value) / 255.0
}

fn sample(position: u32, offset: f32, span: f32, limit: u32) -> Range<usize> {
    let start = (exact(position) - offset) * span;
    let first = saturate(start.floor()).min(limit - 1);
    let end = saturate((start + span).ceil()).clamp(first + 1, limit);
    pixels(first)..pixels(end)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub cell: u32,
}

impl Canvas {
    #[must_use]
    pub fn of_sheet(sheet: aqua_core::Rect, scale: f32) -> Option<Self> {
        let width = sheet.right() - crate::frame::sidebar::COLLAPSED_WIDTH;
        let height = saturate((sheet.h * scale).round());
        let width = saturate((width * exact(height) / sheet.h).ceil());
        (width > 0 && height > 0).then(|| Self {
            width,
            height,
            cell: saturate(scale.round()).max(1),
        })
    }

    const fn columns(self) -> u32 {
        self.width.div_ceil(self.cell)
    }

    const fn rows(self) -> u32 {
        self.height.div_ceil(self.cell)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dots {
    columns: u32,
    inked: Vec<bool>,
}

impl Dots {
    #[must_use]
    pub fn inked(&self, column: u32, row: u32) -> bool {
        self.inked[pixels(row * self.columns + column)]
    }
}

#[must_use]
pub fn dots(picture: &Picture, canvas: Canvas, mode: ThemeMode) -> Dots {
    let (columns, rows) = (canvas.columns(), canvas.rows());
    let (width, height) = picture.luma.dimensions();
    let scale = (exact(columns) / exact(width)).max(exact(rows) / exact(height));
    let span = 1.0 / scale;
    let left = exact(width).mul_add(-scale, exact(columns)) / 2.0;
    let top = exact(height).mul_add(-scale, exact(rows)) / 2.0;
    let samples = (0..columns)
        .map(|column| sample(column, left, span, width))
        .collect::<Vec<_>>();
    let mut inked = Vec::with_capacity(pixels(columns) * pixels(rows));
    for row in 0..rows {
        let fade = fade(exact(row) / exact(rows));
        let vertical = sample(row, top, span, height);
        for (column, horizontal) in (0..columns).zip(&samples) {
            let luma = picture.leveled(picture.mean(horizontal, &vertical));
            let ink = tone(luma, mode) * kept(luma) * fade;
            inked.push(ink >= 1.0 || ink > screen(exact(column), exact(row)));
        }
    }
    Dots { columns, inked }
}

#[must_use]
pub fn paint(dots: &Dots, canvas: Canvas, mode: ThemeMode) -> MonochromeImage {
    let ink = match mode {
        ThemeMode::Dark => [255, 255, 255, alpha(DARK_LIFT, 255.0 - 17.0)],
        ThemeMode::Light => [0, 0, 0, alpha(LIGHT_DEPTH, 250.0)],
    };
    MonochromeImage::from_fn(canvas.width, canvas.height, ink, |x, y| {
        dots.inked(x / canvas.cell, y / canvas.cell)
    })
    .expect("invariant: the engraving canvas fits the image limits")
}

fn tone(luma: f32, mode: ThemeMode) -> f32 {
    let contrasted = (luma - 0.5).mul_add(CONTRAST, 0.5).clamp(0.0, 1.0);
    match mode {
        ThemeMode::Dark => contrasted,
        ThemeMode::Light => 1.0 - contrasted,
    }
}

fn kept(luma: f32) -> f32 {
    let above_shadows = smoothstep(-CUT_SOFTNESS, CUT_SOFTNESS, luma);
    let below_highlights =
        1.0 - smoothstep(CUT_ABOVE - CUT_SOFTNESS, CUT_ABOVE + CUT_SOFTNESS, luma);
    above_shadows * below_highlights
}

fn fade(depth: f32) -> f32 {
    let eased = smoothstep(0.0, 1.0, depth / FADE_REACH);
    FADE.mul_add(eased - 1.0, 1.0)
}

fn screen(column: f32, row: f32) -> f32 {
    let (sin, cos) = SCREEN_ANGLE.sin_cos();
    let u = column.mul_add(cos, row * sin) / SCREEN_PERIOD;
    let v = row.mul_add(cos, -(column * sin)) / SCREEN_PERIOD;
    let tau = core::f32::consts::TAU;
    0.25f32.mul_add(-((tau * u).cos() + (tau * v).cos()), 0.5)
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * 2.0f32.mul_add(-t, 3.0)
}

fn alpha(levels: f32, range: f32) -> u8 {
    crate::measure::channel((levels / range * 255.0).round())
}

const fn pixels(count: u32) -> usize {
    count as usize
}

fn index(fraction: f32, len: usize) -> usize {
    let len =
        u32::try_from(len).expect("invariant: a bundled picture holds fewer than 2^32 pixels");
    pixels(saturate((exact(len) * fraction).floor()).min(len.saturating_sub(1)))
}
