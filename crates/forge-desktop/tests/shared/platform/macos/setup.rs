use super::*;

#[test]
fn setup_asks_for_one_missing_permission_at_a_time_and_then_ends() {
    let step = |screen_recording, control| {
        next_step(
            Grants {
                screen_recording,
                control,
            },
            ControlName::DeviceControl,
        )
    };
    assert_eq!(step(Grant::Missing, Grant::Missing), Step::ScreenRecording);
    assert_eq!(
        step(Grant::Given, Grant::Missing),
        Step::Control(ControlName::DeviceControl)
    );
    assert_eq!(step(Grant::Given, Grant::Given), Step::Finished);
}
