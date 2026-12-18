use editor_core::Display;
use editor_ui::{form::Form, preferences::Zoom};

#[test]
fn a_phone_keeps_its_layout_at_every_scaling_in_both_orientations() {
    for zoom in Zoom::offered() {
        let percent = f32::from(u16::try_from(zoom.percent()).unwrap());
        let logical = |points: f32| points * 100.0 / percent;
        let upright = Form::on(Display::PhoneBrowser, logical(440.0), logical(790.0));
        let sideways = Form::on(Display::PhoneBrowser, logical(956.0), logical(370.0));
        assert_eq!(upright, Form::Narrow, "{zoom:?}");
        assert!(sideways.phone(), "{zoom:?}");
    }
}
