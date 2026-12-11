use aqua_core::{Rect, Size};
use editor_ui::dialog::blurred_areas;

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
