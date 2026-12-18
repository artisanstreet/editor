use editor_core::Display;
use editor_ui::{form::Form, preferences::Zoom};

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "a zoom factor is far inside the range of an f32"
)]
fn a_phone_keeps_its_layout_at_every_scaling_in_both_orientations() {
    let phone = Display::PhoneBrowser;
    for zoom in Zoom::offered() {
        let logical = |points: f32| points / zoom.factor_on(phone) as f32;
        let upright = Form::on(phone, logical(440.0), logical(790.0));
        let sideways = Form::on(phone, logical(956.0), logical(370.0));
        assert_eq!(upright, Form::Narrow, "{zoom:?}");
        assert!(sideways.phone(), "{zoom:?}");
    }
}
