use super::{Viewport, Zoom};
use aqua_core::Point;
use artisan_api::desktop::shared::{At, DisplayId, Extent};

const BAR: f32 = 42.0;

fn id() -> DisplayId {
    DisplayId::stable("main")
}

const fn extent(width: u32, height: u32) -> Extent {
    Extent { width, height }
}

fn viewport(size: (f32, f32), density: f32, zoom: Zoom) -> Viewport {
    let mut viewport = Viewport::new(zoom);
    viewport.size = size;
    viewport.origin = Point::new(0.0, BAR);
    viewport.density = density;
    viewport
}

fn spot(at: At) -> (u32, u32) {
    (at.x, at.y)
}

#[test]
fn letterbox_and_toolbar_do_not_send_clicks_to_the_computer() {
    let layout = viewport((1000.0, 500.0), 1.0, Zoom::Fit).layout(extent(800, 800));
    let target = |x, y| layout.within(id(), Point::new(x, y)).map(spot);
    assert_eq!(target(250.0, BAR), Some((0, 0)));
    assert_eq!(target(500.0, BAR + 250.0), Some((400, 400)));
    assert_eq!(target(500.0, BAR - 1.0), None);
    assert_eq!(target(750.0, BAR + 250.0), None);
}

#[test]
fn a_drag_that_leaves_the_picture_stays_at_its_edge() {
    let layout = viewport((1000.0, 500.0), 1.0, Zoom::Fit).layout(extent(800, 800));
    let at = layout.nearest(id(), Point::new(-40.0, 9000.0));
    assert_eq!((at.x, at.y), (0, 799));
}

#[test]
fn tiles_share_pixel_boundaries_even_with_a_partial_last_row_or_column() {
    for density in [1.0, 1.25, 1.5, 2.0] {
        let layout = viewport((1344.0, 790.0), density, Zoom::Fit).layout(extent(1280, 800));
        let whole = layout.tile((0, 0), extent(1280, 800));
        let right = layout.tile((1024, 0), extent(256, 512));
        let below = layout.tile((512, 512), extent(512, 288));
        let corner = layout.tile((1024, 512), extent(256, 288));
        let meets = |a: f32, b: f32| {
            let edge = (a * density).round();
            assert!(a.mul_add(density, -edge).abs() < 0.001);
            assert!(b.mul_add(density, -edge).abs() < 0.001);
        };
        meets(below.x + below.w, corner.x);
        meets(right.y + right.h, corner.y);
        meets(whole.x + whole.w, corner.x + corner.w);
        meets(whole.y + whole.h, corner.y + corner.h);
    }
}

#[test]
fn zooming_keeps_the_point_under_the_fingers_and_returns_to_fit() {
    let size = extent(1600, 1000);
    let mut view = viewport((800.0, 500.0), 2.0, Zoom::Fit);
    let around = Point::new(600.0, BAR + 100.0);
    let before = view.layout(size).nearest(id(), around);
    view.magnify(size, 2.0, around);
    let after = view.layout(size).nearest(id(), around);
    assert!(before.x.abs_diff(after.x) <= 1 && before.y.abs_diff(after.y) <= 1);
    view.magnify(size, 0.505, around);
    assert_eq!(view.zoom, Zoom::Fit);
    view.magnify(size, 1.01, around);
    view.magnify(size, 1.0, around);
    assert!(view.layout(size).scale > 0.5);
    view.magnify(size, 0.2, around);
    assert_eq!(view.zoom, Zoom::Fit);
}

#[test]
fn panning_stops_at_the_edges_of_the_display() {
    let size = extent(2400, 1500);
    let mut view = viewport((800.0, 500.0), 1.5, Zoom::Actual);
    assert!(view.pan(size, (-9000.0, -9000.0)));
    let corner = view
        .layout(size)
        .nearest(id(), Point::new(799.9, BAR + 499.9));
    assert_eq!((corner.x, corner.y), (2399, 1499));
    assert!(!view.pan(size, (-1.0, 0.0)));
}

#[test]
fn a_pointer_near_the_edge_brings_the_hidden_part_into_view() {
    let size = extent(2000, 2000);
    let mut view = viewport((500.0, 500.0), 1.0, Zoom::Actual);
    assert!(!view.reveal(size, Point::new(250.0, BAR + 250.0)));
    assert!(view.reveal(size, Point::new(495.0, BAR + 250.0)));
    assert!(view.layout(size).x < 0.0);
}
