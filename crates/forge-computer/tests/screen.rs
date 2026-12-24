use super::{Area, Frame, PictureError, Point, show};
use image::DynamicImage;

const fn area(x: f64, y: f64, width: f64, height: f64) -> Area {
    Area {
        x,
        y,
        width,
        height,
    }
}

fn close(at: Option<Point>, x: f64, y: f64) {
    let at = at.expect("a point inside the picture");
    assert!(
        (at.x - x).abs() < 0.01 && (at.y - y).abs() < 0.01,
        "expected {x}, {y}, got {at:?}"
    );
}

#[test]
fn a_point_in_a_shrunk_picture_lands_on_the_window() {
    let frame = Frame::whole(2912, 1456);
    close(frame.native(Point { x: 728.0, y: 100.0 }), 1456.0, 200.0);
    assert_eq!(frame.native(Point { x: 1456.0, y: 5.0 }), None);
}

#[test]
fn a_point_in_an_area_enlarged_twice_lands_on_the_window() {
    let frame = Frame::whole(2912, 1456)
        .enlarge(area(100.0, 100.0, 400.0, 200.0))
        .expect("inside")
        .enlarge(area(0.0, 0.0, 364.0, 182.0))
        .expect("inside");
    close(frame.native(Point { x: 0.0, y: 0.0 }), 200.0, 200.0);
    let whole = Frame::whole(2912, 1456)
        .enlarge(area(100.0, 100.0, 400.0, 200.0))
        .expect("inside");
    close(whole.native(Point { x: 400.0, y: 200.0 }), 600.0, 400.0);
}

#[test]
fn an_area_past_the_edge_is_cut_and_one_outside_is_refused() {
    let image = DynamicImage::new_rgb8(600, 400);
    let whole = Frame::whole(600, 400);
    let (_, picture) =
        show(&image, Some((whole, area(1100.0, 0.0, 400.0, 200.0)))).expect("partly inside");
    assert_eq!((picture.width, picture.height), (100, 200));
    assert!(matches!(
        show(&image, Some((whole, area(5000.0, 0.0, 10.0, 10.0)))),
        Err(PictureError::Outside)
    ));
}
