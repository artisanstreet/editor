use super::{AGENT, FROM_TOUCH, OURS, RIM_TYPEHID, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE, by_a_person};

#[test]
fn only_input_that_did_not_come_from_a_viewer_or_an_agent_counts_as_a_person() {
    assert!(by_a_person(RIM_TYPEMOUSE.0, 0), "the mouse on the desk");
    assert!(by_a_person(RIM_TYPEHID.0, 0), "a finger on the screen");
    assert!(!by_a_person(RIM_TYPEKEYBOARD.0, OURS), "a viewer's key");
    assert!(!by_a_person(RIM_TYPEKEYBOARD.0, AGENT), "an agent's key");
    assert!(
        !by_a_person(RIM_TYPEMOUSE.0, FROM_TOUCH | 0x83),
        "the mouse Windows makes from a viewer's touch"
    );
}
