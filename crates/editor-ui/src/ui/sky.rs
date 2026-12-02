mod sample;

use aqua::gpu::{FragmentShader, ReferenceShader};
use aqua_core::{DisplayItem, Oklch, Rect};
use aqua_ui::element::{Canvas, Container, Element};
use aqua_ui::style::Style;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

pub const KEY: &str = "new-thread-winter-sky";
const RIM_STRIPS: u16 = 12;
const RIM_REACH: f32 = 0.035;

static PROGRAM: LazyLock<Arc<FragmentShader>> = LazyLock::new(|| {
    Arc::new(FragmentShader::precompiled(
        "artisan.winter-sky",
        aqua::include_shader!("winter_sky"),
        Some(ReferenceShader(sample::shade)),
    ))
});

pub fn artwork(
    theme: &super::theme::ArtisanTheme,
    composer_height: Rc<Cell<Option<f32>>>,
    reduced_motion: bool,
) -> Element {
    let background = theme.colors.background.to_paint().to_gpu();
    let palette = [
        Oklch::from_srgb8(7, 11, 36, 1.0),
        Oklch::from_srgb8(16, 26, 74, 1.0),
        Oklch::from_srgb8(31, 58, 122, 1.0),
        Oklch::from_srgb8(78, 122, 176, 1.0),
        Oklch::from_srgb8(168, 195, 220, 1.0),
    ]
    .map(|color| {
        let angle = color.h.to_radians();
        [color.l, color.c * angle.cos(), color.c * angle.sin(), 1.0]
    });
    let mut sunlight = Oklch::new(0.97, 0.012, 220.0).to_gpu();
    sunlight[3] = crate::ui::chrome::card::RADIUS - 2.0;
    let canvas = Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            let mut parameters = Vec::with_capacity(36);
            parameters.extend(background);
            for color in palette {
                parameters.extend(color);
            }
            parameters.extend(sunlight);
            let horizon = (composer_height
                .get()
                .unwrap_or(88.0)
                .mul_add(-0.5, bounds.h * 0.5)
                - 42.0)
                .max(bounds.h * 0.22)
                / bounds.h.max(1.0);
            parameters.extend([horizon, 0.0, 0.0, 0.0]);
            let shader = |area: Rect, frame: [f32; 4], animated: bool| {
                let mut framed = parameters.clone();
                framed.extend(frame);
                DisplayItem::Shader {
                    bounds: area,
                    program: Arc::clone(&PROGRAM),
                    parameters: framed.into(),
                    animated,
                }
            };
            let sky = shader(bounds, [0.0; 4], false);
            if reduced_motion {
                return vec![sky];
            }
            std::iter::once(sky)
                .chain(rim_strips(bounds, horizon).into_iter().map(|strip| {
                    let frame = [strip.x - bounds.x, strip.y - bounds.y, bounds.w, bounds.h];
                    shader(strip, frame, true)
                }))
                .collect()
        })
        .build();
    Container::new()
        .style(Style::new().absolute_at(Some(2.0), Some(2.0), Some(2.0), Some(2.0)))
        .child(canvas)
        .build()
        .with_key(KEY)
        .exclude_from_hit_testing()
}

pub fn rim_strips(bounds: Rect, horizon: f32) -> Vec<Rect> {
    let unit = bounds.w.min(bounds.h * 1.4).max(1.0);
    let half = bounds.w * 0.5 / unit;
    let column = bounds.w / f32::from(RIM_STRIPS);
    let row = |y: f32| y.mul_add(unit, horizon.mul_add(bounds.h, bounds.y));
    (0..RIM_STRIPS)
        .map(|strip| {
            let left = f32::from(strip).mul_add(column, bounds.x);
            let near = (left - bounds.x) / unit - half;
            let far = near + column / unit;
            let lowest = if near <= 0.0 && far >= 0.0 {
                0.0
            } else {
                near.abs().min(far.abs())
            };
            let highest = near.abs().max(far.abs());
            Rect::from_edges(
                left.floor(),
                row((0.16 * lowest).mul_add(lowest, -RIM_REACH))
                    .floor()
                    .max(bounds.y),
                (left + column).ceil().min(bounds.right()),
                row((0.16 * highest).mul_add(highest, RIM_REACH))
                    .ceil()
                    .min(bounds.bottom()),
            )
        })
        .filter(|strip| !strip.is_empty())
        .collect()
}

#[cfg(test)]
#[path = "../../tests/ui/sky.rs"]
mod tests;
