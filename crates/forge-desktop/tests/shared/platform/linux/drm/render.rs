use super::{corners, samples};
use desktop_service::platform::linux::device::Turn;

#[test]
fn a_whole_screen_layer_covers_the_whole_target() {
    assert_eq!(
        corners([0.0, 0.0, 200.0, 100.0], (200.0, 100.0)),
        [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0]
    );
}

#[test]
fn turned_layers_sample_the_same_corner_as_the_direct_path() {
    let whole = [0.0, 0.0, 1.0, 1.0];
    let first = |turn, mirrored| {
        let corners = samples(whole, turn, mirrored, false);
        (corners[0], corners[1])
    };
    assert_eq!(first(Turn::None, false), (0.0, 0.0));
    assert_eq!(first(Turn::Quarter, false), (1.0, 0.0));
    assert_eq!(first(Turn::Half, false), (1.0, 1.0));
    assert_eq!(first(Turn::ThreeQuarters, false), (0.0, 1.0));
    assert_eq!(first(Turn::Quarter, true), (0.0, 0.0));
}
