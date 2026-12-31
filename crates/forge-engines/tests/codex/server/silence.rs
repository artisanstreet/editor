use super::*;

fn after(sweeps: u32, from: Silence) -> Silence {
    (0..sweeps).fold(from, |silence, _| silence.after_sweep())
}

#[test]
fn a_silent_server_is_asked_first_and_given_five_minutes_to_answer() {
    assert_eq!(after(1, Silence::Heard), Silence::Quiet);
    assert_eq!(after(2, Silence::Heard), Silence::Asked { sweeps: 0 });
    assert_ne!(
        after(1 + UNANSWERED_SWEEPS, Silence::Heard),
        Silence::Unresponsive
    );
    assert_eq!(
        after(2 + UNANSWERED_SWEEPS, Silence::Heard),
        Silence::Unresponsive
    );
}
