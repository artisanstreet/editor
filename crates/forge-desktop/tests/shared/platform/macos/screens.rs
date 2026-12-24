use super::*;

fn screen(number: u32, bounds: CGRect, percent: u16) -> Screen {
    let ratio = f64::from(percent) / 100.0;
    Screen {
        number,
        bounds,
        asleep: false,
        primary: number == 1,
        display: Display {
            id: DisplayId::stable(&number.to_string()),
            name: "Display".to_owned(),
            position: Position { x: 0, y: 0 },
            pixels: Extent {
                width: whole(bounds.size.width * ratio),
                height: whole(bounds.size.height * ratio),
            },
            scale: Scale::try_from(percent).unwrap(),
            rotation: Rotation::Upright,
        },
    }
}

fn desk() -> [Screen; 2] {
    [
        screen(
            1,
            CGRect::new(
                CGPoint::new(0.0, 0.0),
                objc2_core_foundation::CGSize::new(1920.0, 1080.0),
            ),
            200,
        ),
        screen(
            2,
            CGRect::new(
                CGPoint::new(-1280.0, 100.0),
                objc2_core_foundation::CGSize::new(1280.0, 720.0),
            ),
            100,
        ),
    ]
}

#[test]
fn a_viewer_pixel_lands_on_the_same_spot_of_a_scaled_or_offset_display_and_back() {
    let desk = desk();
    for (screen, x, y, point) in [
        (&desk[0], 1000, 500, CGPoint::new(500.0, 250.0)),
        (&desk[1], 10, 20, CGPoint::new(-1270.0, 120.0)),
    ] {
        let at = At {
            display: screen.display.id,
            x,
            y,
        };
        assert_eq!(screen.point(at), point);
        assert_eq!(at_point(&desk, point), Some(at));
    }
}

#[test]
fn a_pixel_outside_the_picture_stays_on_its_display() {
    let desk = desk();
    let point = desk[1].point(At {
        display: desk[1].display.id,
        x: 99_999,
        y: 99_999,
    });
    assert_eq!(point, CGPoint::new(-1.0, 819.0));
}

#[test]
fn a_turned_display_is_reported_in_quarter_turns() {
    assert_eq!(
        [0.0, 90.0, 180.0, 270.0, 360.0].map(rotation),
        [
            Rotation::Upright,
            Rotation::Quarter,
            Rotation::Half,
            Rotation::ThreeQuarters,
            Rotation::Upright,
        ]
    );
}
