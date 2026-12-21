use super::{Layout, Viewport};
use crate::shell::layout::TITLEBAR_HEIGHT as BAR;
use aqua_core::Point;

#[test]
fn letterbox_and_toolbar_do_not_send_clicks_to_the_host() {
    let target = |x, y| {
        Layout::new((1000.0, 500.0), (800, 800), None, (0.0, 0.0)).position(
            (1000.0, 500.0),
            BAR,
            Point { x, y },
        )
    };
    assert_eq!(target(250.0, BAR), Some((0, 0)));
    assert_eq!(target(500.0, BAR + 250.0), Some((400, 400)));
    assert_eq!(target(500.0, BAR - 1.0), None);
    assert_eq!(target(750.0, BAR + 250.0), None);
}

#[test]
fn physical_pixels_stay_aligned_after_panning_on_a_scaled_monitor() {
    let view = (800.0, 500.0);
    let layout = Layout::new(view, (2400, 1500), Some(1.5), (-2000.0, -100.2));
    assert_eq!(
        layout.position(view, BAR, Point { x: 0.0, y: BAR }),
        Some((1200, 150))
    );
    assert_eq!(
        layout.position(
            view,
            BAR,
            Point {
                x: 1.0,
                y: BAR - 1.0
            }
        ),
        None
    );
}

#[test]
fn scaled_patches_share_pixel_boundaries_even_with_a_partial_last_row_or_column() {
    for (scale, top) in [(1.0, BAR), (1.25, 38.4), (1.5, 31.25), (2.0, 49.75)] {
        let viewport = Viewport {
            size: (1344.0, 840.0 - top),
            top,
            scale,
            ..Viewport::default()
        };
        let layout = Layout::new(viewport.size, (1280, 800), None, (0.0, 0.0));
        let whole = viewport.tile(&layout, (0, 0), (1280, 800));
        let right = viewport.tile(&layout, (1024, 0), (256, 512));
        let below = viewport.tile(&layout, (512, 512), (512, 288));
        let corner = viewport.tile(&layout, (1024, 512), (256, 288));
        let px = |v: f32| (v * scale).round();
        let meets = |a: f32, b: f32| {
            let edge = px(a);
            assert!(a.mul_add(scale, -edge).abs() < 0.001);
            assert!(b.mul_add(scale, -edge).abs() < 0.001);
        };
        meets(below.x + below.w, corner.x);
        meets(top + right.y + right.h, top + corner.y);
        meets(whole.x + whole.w, corner.x + corner.w);
        meets(top + whole.y + whole.h, top + corner.y + corner.h);
        assert!(corner.w > 0.0 && corner.h > 0.0);
    }
}
