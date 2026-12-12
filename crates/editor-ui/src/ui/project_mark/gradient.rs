use crate::ui::{
    chrome::card::{POLAR_BLUE, POLAR_HAZE, POLAR_NAVY, POLAR_SKY, hex},
    theme::{Oklch, ThemeMode},
};
use aqua::images::{DecodedImage, MediaError};
use aqua_media::decode::{decode_bytes, still::dimensions};
use artisan_api::Edge;
use color::{OpaqueColor, Srgb};
use editor_assets::AssetId;
use std::sync::Arc;

const CENTER_Y: f32 = 1.25;
const RADIUS_X: f32 = 1.3;
const RADIUS_Y: f32 = 1.4;

fn stops(mode: ThemeMode) -> [(f32, Oklch); 4] {
    match mode {
        ThemeMode::Light => [
            (0.0, POLAR_HAZE),
            (0.25, POLAR_SKY),
            (0.58, POLAR_BLUE),
            (0.92, POLAR_NAVY),
        ],
        ThemeMode::Dark => [
            (0.0, POLAR_HAZE),
            (0.16, POLAR_HAZE),
            (0.57, POLAR_SKY),
            (0.92, POLAR_BLUE.animate_to(POLAR_SKY, 0.47)),
        ],
    }
}

pub(super) fn repository(asset: AssetId, mode: ThemeMode) -> Arc<str> {
    let source = editor_assets::get(asset).source;
    let colors = stops(mode)
        .map(|(offset, color)| format!(r#"<stop offset="{offset}" stop-color="{}"/>"#, hex(color)))
        .concat();
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><mask id="mark" mask-type="alpha">{source}</mask><radialGradient id="polar" cx="0" cy="0" r="1" gradientTransform="translate(0.5 {CENTER_Y}) scale({RADIUS_X} {RADIUS_Y})">{colors}</radialGradient></defs><rect width="64" height="64" fill="url(#polar)" mask="url(#mark)"/></svg>"#
    )
    .into()
}

fn luma([r, g, b, _]: [u8; 4]) -> f32 {
    0.2126f32.mul_add(
        f32::from(r),
        0.7152f32.mul_add(f32::from(g), 0.0722 * f32::from(b)),
    ) / 255.0
}

fn reinforce(image: &DecodedImage, x: u32, y: u32, pixel: [u8; 4]) -> [u8; 4] {
    [
        (x.saturating_sub(1), y),
        (x + 1, y),
        (x, y.saturating_sub(1)),
        (x, y + 1),
    ]
    .into_iter()
    .filter_map(|(x, y)| image.pixel_at(x, y))
    .fold(pixel, |center, [r, g, b, a]| {
        let alpha = a - a / 4;
        if alpha > center[3] {
            [r, g, b, alpha]
        } else {
            center
        }
    })
}

pub(super) fn paint(bytes: &[u8], mode: ThemeMode) -> Result<DecodedImage, MediaError> {
    let (width, height) = dimensions(bytes)?;
    if width.max(height) > Edge::SMALLEST.pixels() {
        return Err(MediaError::DimensionsTooLarge(width, height));
    }
    let image = decode_bytes(bytes)?;
    let width = image.width();
    let height = image.height();
    let pixels = image.pixels().as_chunks::<4>().0;
    let mut total = 0.0;
    let mut weight = 0.0;
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for (index, &pixel) in (0u32..).zip(pixels) {
        if pixel[3] != 0 {
            let alpha = f32::from(pixel[3]);
            total = luma(pixel).mul_add(alpha, total);
            weight += alpha;
            let (x, y) = (index % width, index / width);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if weight == 0.0 {
        return Err(MediaError::Empty);
    }
    let average = total / weight;
    let palette = stops(mode).map(|(position, color)| {
        let rgb = color.to_srgb();
        (position, OpaqueColor::<Srgb>::new([rgb.r, rgb.g, rgb.b]))
    });
    let coordinate = |value: u32| {
        f32::from(u16::try_from(value).expect("invariant: a thumbnail fits in 16 bits"))
    };
    let mut output = vec![0; image.pixels().len()];
    let x_offset = (width - (right - left)) / 2;
    let y_offset = (height - (bottom - top)) / 2;
    let coverage = weight / (255.0 * coordinate(right - left) * coordinate(bottom - top));
    let fine_lines = width.max(height) >= 96 && coverage < 0.32;
    for y in top..bottom {
        let dest_y = y - top + y_offset;
        let dy = ((coordinate(dest_y) + 0.5) / coordinate(height) - CENTER_Y) / RADIUS_Y;
        for x in left..right {
            let pixel = pixels[(y * width + x) as usize];
            let pixel = if fine_lines {
                reinforce(&image, x, y, pixel)
            } else {
                pixel
            };
            if pixel[3] == 0 {
                continue;
            }
            let dest_x = x - left + x_offset;
            let dx = ((coordinate(dest_x) + 0.5) / coordinate(width) - 0.5) / RADIUS_X;
            let distance = (average - luma(pixel)).mul_add(0.75, dx.hypot(dy));
            let index = palette.partition_point(|&(p, _)| p < distance).clamp(1, 3);
            let (start, from) = palette[index - 1];
            let (end, to) = palette[index];
            let t = ((distance - start) / (end - start)).clamp(0.0, 1.0);
            let color = from.lerp_rect(to, t).to_rgba8();
            let i = (dest_y * width + dest_x) as usize * 4;
            output[i..i + 4].copy_from_slice(&[color.r, color.g, color.b, pixel[3]]);
        }
    }
    DecodedImage::from_rgba(width, height, output)
}
