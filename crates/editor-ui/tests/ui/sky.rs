use aqua_core::Rect;

#[path = "sky/sample.rs"]
mod shading;

fn frame(width: f32, height: f32) -> Rect {
    Rect {
        x: 2.0,
        y: 2.0,
        w: width,
        h: height,
    }
}

fn rim_points(bounds: Rect, horizon: f32, reach: f32) -> Vec<(f32, f32)> {
    let unit = bounds.w.min(bounds.h * 1.4);
    (0_u16..=400)
        .flat_map(|column| {
            let x = bounds.x + bounds.w * f32::from(column) / 400.0;
            let curve = 0.16 * ((x - bounds.x) / unit - bounds.w * 0.5 / unit).powi(2);
            [-reach, 0.0, reach].map(|offset| {
                let y = (curve + offset).mul_add(unit, horizon.mul_add(bounds.h, bounds.y));
                (x.min(bounds.right() - 0.01), y)
            })
        })
        .filter(|(_, y)| *y >= bounds.y && *y < bounds.bottom())
        .collect()
}

#[test]
fn every_moving_rim_pixel_sits_inside_an_animated_strip() {
    for (width, height, horizon) in [
        (1288.0, 666.0, 0.41),
        (900.0, 700.0, 0.3),
        (2400.0, 620.0, 0.22),
    ] {
        let bounds = frame(width, height);
        let strips = super::rim_strips(bounds, horizon);
        for (x, y) in rim_points(bounds, horizon, 0.03) {
            assert!(
                strips.iter().any(|strip| x >= strip.x
                    && x < strip.right()
                    && y >= strip.y
                    && y < strip.bottom()),
                "rim point ({x}, {y}) of a {width}x{height} sky is outside every strip"
            );
        }
    }
}

#[test]
fn the_animated_strips_cover_a_small_part_of_the_sky() {
    for (width, height, horizon) in [
        (1288.0, 666.0, 0.41),
        (1920.0, 1080.0, 0.4),
        (2400.0, 620.0, 0.22),
    ] {
        let bounds = frame(width, height);
        let animated: f32 = super::rim_strips(bounds, horizon)
            .iter()
            .map(|strip| strip.w * strip.h)
            .sum();
        let share = animated / (bounds.w * bounds.h);
        assert!(
            share < 0.2,
            "{width}x{height}: strips animate {share:.2} of the sky"
        );
    }
}
