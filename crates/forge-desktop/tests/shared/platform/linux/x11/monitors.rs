use super::{Arrangement, Output};
use crate::shared::platform::linux::compositor::layout::{Logical, Turn};
use artisan_api::desktop::shared::{At, Extent};

fn output(connector: &str, width: u32, height: u32) -> Output {
    Output {
        connector: connector.to_owned(),
        label: connector.to_owned(),
        hardware: String::new(),
        mode: Extent { width, height },
        turn: Turn::default(),
        logical: Logical {
            x: 0,
            y: 0,
            width,
            height,
        },
    }
}

#[test]
fn positions_find_the_monitor_under_them() {
    let (left, right) = (output("DP-1", 1000, 800), output("DP-2", 600, 800));
    let ids = (left.id(), right.id());
    let arrangement = Arrangement::new(150, vec![(left, (0, 0)), (right, (1000, 0))]);
    let at = |display, x, y| Some(At { display, x, y });
    assert_eq!(arrangement.at(999, 5), at(ids.0, 999, 5));
    assert_eq!(arrangement.at(1000, 5), at(ids.1, 0, 5));
    assert_eq!(arrangement.at(1600, 5), None);
    let monitor = arrangement.find(ids.1).unwrap();
    assert_eq!(monitor.root(5, 9999), (1005, 799));
    let displays = arrangement.layout.displays().unwrap();
    assert_eq!(displays.all()[0].scale.percent(), 150);
    assert_eq!(displays.all()[1].position.x, 666);
}
