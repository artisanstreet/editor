use aqua_core::DisplayItem;
use aqua_ui::{
    element::{Canvas, Element},
    style::Style,
};
use std::fmt::Write;

const CURVATURE: f32 = 1.1;
const BANDS: [(f32, &str); 16] = [
    (0.0, "#99b8d8"),
    (0.05, "#8eafd2"),
    (0.1, "#7a9fc8"),
    (0.15, "#6891bf"),
    (0.2, "#5883b6"),
    (0.25, "#4b77ae"),
    (0.3, "#3f6aa4"),
    (0.35, "#365e9b"),
    (0.4, "#2e5392"),
    (0.46, "#274888"),
    (0.52, "#223e7f"),
    (0.6, "#1d3675"),
    (0.7, "#172964"),
    (0.8, "#121f54"),
    (0.9, "#0e1642"),
    (1.0, "#0b1238"),
];

fn svg(width: f32, height: f32, horizon: f32) -> String {
    let planet = width * CURVATURE;
    let radius = planet + horizon;
    let stops = BANDS
        .iter()
        .fold(String::new(), |mut stops, (altitude, color)| {
            let offset = altitude.mul_add(horizon, planet) / radius;
            write!(stops, r#"<stop offset="{offset}" stop-color="{color}"/>"#)
                .expect("invariant: writing to a string succeeds");
            stops
        });
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}"><defs><radialGradient id="sky" gradientUnits="userSpaceOnUse" cx="{center}" cy="{radius}" r="{radius}">{stops}</radialGradient></defs><rect width="{width}" height="{height}" fill="url(#sky)"/></svg>"#,
        center = width / 2.0,
    )
}

pub(super) fn backdrop(horizon: f32) -> Element {
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            vec![DisplayItem::SvgMask {
                bounds,
                source: svg(bounds.w, bounds.h, horizon).into(),
                tint: None,
                opacity: 1.0,
            }]
        })
        .build()
        .aria_hidden()
        .exclude_from_hit_testing()
}
