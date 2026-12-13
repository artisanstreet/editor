use super::Layout;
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
