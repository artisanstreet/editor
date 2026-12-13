use crate::measure::{exact, narrow, saturate};
use crate::ui::theme::ThemeMode;
use editor_core::Artwork;
use image::RgbaImage;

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
    width: u32,
    height: u32,
    sums: Vec<u32>,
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
            .to_luma8();
        let (width, height) = luma.dimensions();
        let stride = pixels(width) + 1;
        let mut sums = vec![0u32; stride * (pixels(height) + 1)];
        let mut histogram = [0u32; 256];
        let raw = luma.as_raw();
        for y in 0..pixels(height) {
            let mut row = 0u32;
            let row_offset = y * pixels(width);
            for x in 0..pixels(width) {
                let sample = raw[row_offset + x];
                histogram[usize::from(sample)] += 1;
                row += u32::from(sample);
                sums[(y + 1) * stride + x + 1] = sums[y * stride + x + 1] + row;
            }
        }
        let total = pixels(width) * pixels(height);
        let at = |fraction: f32| {
            let target = index(fraction, total);
            let mut seen = 0usize;
            for (value, count) in histogram.iter().enumerate() {
                seen += *count as usize;
                if seen > target {
                    return exact(
                        u32::try_from(value).expect("invariant: histogram index fits u32"),
                    ) / 255.0;
                }
            }
            1.0
        };
        Self {
            width,
            height,
            sums,
            low: at(LEVELS_LOW),
            high: at(LEVELS_HIGH),
        }
    }

    #[must_use]
    pub fn from_luma(width: u32, height: u32, luma: &[f32]) -> Self {
        assert_eq!(
            luma.len(),
            pixels(width) * pixels(height),
            "invariant: a {width}x{height} picture holds one luma per pixel"
        );
        let stride = pixels(width) + 1;
        let mut sums = vec![0u32; stride * (pixels(height) + 1)];
        for y in 0..pixels(height) {
            let mut row = 0u32;
            for x in 0..pixels(width) {
                row += u32::from(crate::measure::channel(
                    (luma[y * pixels(width) + x].clamp(0.0, 1.0) * 255.0).round(),
                ));
                sums[(y + 1) * stride + x + 1] = sums[y * stride + x + 1] + row;
            }
        }
        let mut sorted = luma.to_vec();
        sorted.sort_by(f32::total_cmp);
        let at = |fraction: f32| sorted[index(fraction, sorted.len())];
        Self {
            width,
            height,
            sums,
            low: at(LEVELS_LOW),
            high: at(LEVELS_HIGH),
        }
    }

    fn mean(&self, left: f32, top: f32, right: f32, bottom: f32) -> f32 {
        let clamp = |value: f32, limit: u32| pixels(saturate(value.clamp(0.0, exact(limit))));
        let x0 = clamp(left.floor(), self.width - 1);
        let y0 = clamp(top.floor(), self.height - 1);
        let x1 = clamp(right.ceil(), self.width).max(x0 + 1);
        let y1 = clamp(bottom.ceil(), self.height).max(y0 + 1);
        let stride = pixels(self.width) + 1;
        let total = (u64::from(self.sums[y1 * stride + x1])
            + u64::from(self.sums[y0 * stride + x0]))
            - (u64::from(self.sums[y0 * stride + x1]) + u64::from(self.sums[y1 * stride + x0]));
        narrow(
            crate::measure::index(usize::try_from(total).expect("invariant: box sum fits usize"))
                / (255.0 * crate::measure::index((x1 - x0) * (y1 - y0))),
        )
    }

    fn leveled(&self, luma: f32) -> f32 {
        ((luma - self.low) / (self.high - self.low).max(1e-3)).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub cell: u32,
}

impl Canvas {
    #[must_use]
    pub(crate) fn of_panel(width: f32, height: f32, scale: f32) -> Option<Self> {
        let device = |logical: f32| saturate((logical * scale).round());
        let (width, height) = (device(width), device(height));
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
    let scale = (exact(columns) / exact(picture.width)).max(exact(rows) / exact(picture.height));
    let span = 1.0 / scale;
    let offset = (
        exact(picture.width).mul_add(-scale, exact(columns)) / 2.0,
        exact(picture.height).mul_add(-scale, exact(rows)) / 2.0,
    );
    let mut inked = Vec::with_capacity(pixels(columns) * pixels(rows));
    for row in 0..rows {
        let fade = fade(exact(row) / exact(rows));
        let top = (exact(row) - offset.1) * span;
        for column in 0..columns {
            let left = (exact(column) - offset.0) * span;
            let luma = picture.leveled(picture.mean(left, top, left + span, top + span));
            let ink = tone(luma, mode) * kept(luma) * fade;
            inked.push(ink >= 1.0 || ink > screen(exact(column), exact(row)));
        }
    }
    Dots { columns, inked }
}

#[must_use]
pub fn paint(dots: &Dots, canvas: Canvas, mode: ThemeMode) -> RgbaImage {
    let ink = match mode {
        ThemeMode::Dark => image::Rgba([255, 255, 255, alpha(DARK_LIFT, 255.0 - 17.0)]),
        ThemeMode::Light => image::Rgba([0, 0, 0, alpha(LIGHT_DEPTH, 250.0)]),
    };
    let blank = image::Rgba([0, 0, 0, 0]);
    RgbaImage::from_fn(canvas.width, canvas.height, |x, y| {
        if dots.inked(x / canvas.cell, y / canvas.cell) {
            ink
        } else {
            blank
        }
    })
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
