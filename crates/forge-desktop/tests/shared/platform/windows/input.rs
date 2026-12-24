use super::{normalized, turned};
use artisan_api::desktop::shared::Wheel;

#[test]
fn pointer_positions_land_on_the_pixel_they_name() {
    for (start, length) in [(-1080, 4920), (0, 1920), (-7680, 15360)] {
        for value in [start, start + 1, start + length / 3, start + length - 1] {
            let sent = i64::from(normalized(value, start, length));
            let landed = sent * i64::from(length) / 65_536 + i64::from(start);
            assert_eq!(landed, i64::from(value), "{value} on {start}+{length}");
        }
    }
}

#[test]
fn pixel_scrolling_becomes_parts_of_a_notch() {
    assert_eq!(turned(Wheel::Pixels { x: -50, y: 100 }), (-60, 120));
}
