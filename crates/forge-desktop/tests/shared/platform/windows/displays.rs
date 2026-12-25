use super::{locate, place};
use artisan_api::desktop::shared::{
    At, Display, DisplayId, Displays, Extent, Position, Rotation, Scale,
};

fn display(name: &str, x: i32, y: i32, width: u32, height: u32) -> Display {
    Display {
        id: DisplayId::stable(name),
        name: name.to_owned(),
        position: Position { x, y },
        pixels: Extent { width, height },
        scale: Scale::try_from(100).expect("100% is a scale"),
        rotation: Rotation::Upright,
    }
}

#[test]
fn points_are_found_on_displays_left_of_and_above_the_main_one() {
    let main = display("main", 0, 0, 3840, 2160);
    let left = display("left", -1080, -300, 1080, 1920);
    let (main_id, left_id) = (main.id, left.id);
    let displays = Displays::new(main_id, vec![main, left]).expect("two displays");
    let corner = At {
        display: left_id,
        x: 1079,
        y: 0,
    };
    assert_eq!(
        locate(&displays, -1, -300),
        Some(corner),
        "the left display"
    );
    assert_eq!(place(&displays, corner), Some((-1, -300)), "and back");
    assert_eq!(locate(&displays, -1, 1700), None, "below the left display");
    assert_eq!(
        place(
            &displays,
            At {
                display: main_id,
                x: 9999,
                y: 9999
            }
        ),
        Some((3839, 2159)),
        "a point past the edge stays on its display"
    );
}
