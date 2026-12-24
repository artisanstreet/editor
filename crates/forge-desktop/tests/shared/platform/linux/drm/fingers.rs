use super::{place, strike, stylus};
use crate::shared::platform::linux::compositor::keyboard::Chord;
use artisan_api::desktop::shared::{Pen, Phase, Pressure};
use desktop_service::platform::linux::device::{Gesture, Place, Tip};

#[test]
fn places_stay_inside_the_layout() {
    assert_eq!(place((50, 0), (100, 100)), Place { x: 32767, y: 0 });
    assert_eq!(place((300, 100), (100, 100)), Place { x: 65535, y: 65535 });
}

#[test]
fn modifiers_wrap_the_key_and_leave_in_reverse() {
    let chord = Chord {
        modifiers: vec![42, 100],
        key: 26,
    };
    let keys: Vec<_> = strike(&chord)
        .into_iter()
        .map(|gesture| {
            let Gesture::Key { code, down } = gesture else {
                panic!("only keys are struck, not {gesture:?}");
            };
            (code, down)
        })
        .collect();
    assert_eq!(
        keys,
        [
            (42, true),
            (100, true),
            (26, true),
            (26, false),
            (100, false),
            (42, false)
        ]
    );
}

#[test]
fn a_lifted_pen_stays_near_until_it_is_cancelled() {
    let pen = Pen {
        pressure: Pressure::try_from(512).unwrap(),
        tilt_x: 0,
        tilt_y: 0,
        eraser: false,
        barrel: false,
    };
    let tip = |phase| stylus(Place { x: 0, y: 0 }, phase, pen).tip;
    assert_eq!(tip(Phase::Move), Tip::Touching { pressure: 512 });
    assert_eq!(tip(Phase::Up), Tip::Near);
    assert_eq!(tip(Phase::Cancel), Tip::Away);
}
