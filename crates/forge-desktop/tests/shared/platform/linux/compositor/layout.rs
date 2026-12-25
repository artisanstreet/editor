use super::*;

fn output(connector: &str, mode: (u32, u32), turn: u32, logical: (i32, i32, u32, u32)) -> Output {
    Output {
        connector: connector.to_owned(),
        label: connector.to_owned(),
        hardware: "maker|model".to_owned(),
        mode: Extent {
            width: mode.0,
            height: mode.1,
        },
        turn: Turn::from_wire(turn).unwrap(),
        logical: Logical {
            x: logical.0,
            y: logical.1,
            width: logical.2,
            height: logical.3,
        },
    }
}

fn desk() -> Layout {
    Layout::new(vec![
        output("DP-2", (1920, 1080), 3, (1707, -200, 1080, 1920)),
        output("DP-1", (2560, 1440), 0, (0, 0, 1707, 960)),
    ])
}

#[test]
fn a_scaled_and_a_rotated_display_report_the_pixels_a_person_sees() {
    let displays = desk().displays().unwrap();
    let rotated = displays
        .all()
        .iter()
        .find(|display| display.name == "DP-2")
        .unwrap();
    let scaled = displays
        .all()
        .iter()
        .find(|display| display.name == "DP-1")
        .unwrap();
    assert_eq!((rotated.pixels.width, rotated.pixels.height), (1080, 1920));
    assert_eq!(rotated.rotation, Rotation::Quarter);
    assert_eq!(scaled.scale.percent(), 150);
}

#[test]
fn every_corner_pixel_maps_into_its_own_display_and_back() {
    let layout = desk();
    for output in layout.outputs() {
        let pixels = output.pixels();
        for (x, y) in [
            (0, 0),
            (pixels.width - 1, 0),
            (0, pixels.height - 1),
            (pixels.width - 1, pixels.height - 1),
            (pixels.width / 3, pixels.height / 7),
        ] {
            let at = At {
                display: output.id(),
                x,
                y,
            };
            let spot = layout.spot(at).unwrap();
            assert_eq!(layout.at(spot), Some(at), "{} {x} {y}", output.connector);
        }
    }
}

#[test]
fn the_pointer_position_counts_from_the_corner_of_the_whole_desk() {
    let layout = desk();
    let place = layout.fraction(Spot { x: 0.0, y: -200.0 }).unwrap();
    assert_eq!((place.x, place.y), (0, 0));
    let end = layout
        .fraction(Spot {
            x: 1707.0 + 1080.0,
            y: 1720.0,
        })
        .unwrap();
    assert_eq!((end.x, end.y), (end.width, end.height));
}

#[test]
fn a_desk_without_a_usable_display_has_none() {
    let layout = Layout::new(vec![output("DP-1", (0, 0), 0, (0, 0, 0, 0))]);
    assert_eq!(layout.displays(), None);
}

#[test]
fn a_pointer_reported_in_points_is_shown_on_the_pixel_it_was_aimed_at() {
    let output = output("Virtual-1", (1280, 800), 0, (100, 0, 1024, 640));
    let aimed = output.spot(1200, 700);
    for (reported, measure) in [
        ((960, 560), Measure::Points),
        ((1200, 700), Measure::Pixels),
    ] {
        for before in [Measure::Pixels, Measure::Points] {
            let learned = before.learn(&output, aimed, reported);
            assert_eq!(learned, measure);
            assert_eq!(learned.pixel(&output, reported), Some((1200, 700)));
        }
    }
    let on_the_way = (300, 300);
    assert_eq!(
        Measure::Points.learn(&output, aimed, on_the_way),
        Measure::Points
    );
    assert_eq!(Measure::Points.pixel(&output, (1024, 5)), None);
}
