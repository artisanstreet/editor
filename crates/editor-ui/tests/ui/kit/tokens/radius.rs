use super::close;
use editor_ui::kit::{Radius, concentric};

#[test]
fn every_radius_is_its_parent_minus_the_inset() {
    for radius in Radius::ALL {
        if let Some((outer, inset)) = radius.parent() {
            assert_eq!(
                outer.inset(inset),
                Some(radius),
                "{outer:?} inset by {inset:?}"
            );
        }
    }
}

#[test]
fn concentric_insets_deeper_than_the_radius_clamp_to_square() {
    assert!(
        close(concentric(2.0, 6.0), 0.0),
        "insets deeper than the radius clamp to square"
    );
}
