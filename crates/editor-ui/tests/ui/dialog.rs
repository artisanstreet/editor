use aqua_core::{Rect, Size};
use editor_ui::dialog::{beside_strip, blurred_areas};

#[test]
fn soft_backdrop_blurs_the_title_strip_beside_the_window_controls() {
    let areas = blurred_areas(
        Size {
            w: 1200.0,
            h: 800.0,
        },
        Size { w: 138.0, h: 48.0 },
    );
    assert_eq!(
        areas,
        vec![
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1062.0,
                h: 48.0
            },
            Rect {
                x: 0.0,
                y: 48.0,
                w: 1200.0,
                h: 752.0
            },
        ]
    );
}

#[test]
fn soft_backdrop_blurs_the_whole_window_without_drawn_controls() {
    let areas = blurred_areas(
        Size {
            w: 1200.0,
            h: 800.0,
        },
        Size { w: 0.0, h: 0.0 },
    );
    assert_eq!(
        areas,
        vec![Rect {
            x: 0.0,
            y: 0.0,
            w: 1200.0,
            h: 800.0
        }]
    );
}

#[test]
fn the_backdrop_leaves_a_strip_beside_the_dialog_uncovered() {
    let viewport = Size { w: 951.0, h: 669.0 };
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        w: 951.0,
        h: 669.0,
    };
    let strip = |left, right| aqua_core::Insets {
        left,
        right,
        top: 0.0,
        bottom: 0.0,
    };
    assert_eq!(
        beside_strip(whole, viewport, strip(0.0, 84.0)),
        Some(Rect { w: 867.0, ..whole })
    );
    assert_eq!(
        beside_strip(whole, viewport, strip(84.0, 0.0)),
        Some(Rect {
            x: 84.0,
            w: 867.0,
            ..whole
        })
    );
    let corner = Rect {
        x: 900.0,
        w: 51.0,
        ..whole
    };
    assert_eq!(beside_strip(corner, viewport, strip(0.0, 84.0)), None);
}
