use super::*;

const TICK: Duration = Duration::from_millis(100);

#[test]
fn a_burst_of_short_commands_keeps_the_hint_until_one_state_lasts() {
    let start = Instant::now();
    let mut hint = SteerHint::default().observe(Some(Steer::Queue), start);
    let mut now = start;
    for _ in 0..10 {
        for current in [Steer::Interrupt, Steer::Queue] {
            now += TICK;
            hint = hint.observe(Some(current), now).settle(now);
            assert_eq!(hint.shown(), Steer::Queue);
        }
    }

    hint = hint.observe(Some(Steer::Interrupt), now);
    let due = hint
        .deadline()
        .expect("the composer wakes to show the change");
    assert_eq!(hint.settle(now + TICK).shown(), Steer::Queue);
    hint = hint.settle(due);
    assert_eq!(hint.shown(), Steer::Interrupt);
    assert_eq!(hint.deadline(), None);

    hint = hint.observe(Some(Steer::Queue), due + TICK);
    hint = hint.observe(Some(Steer::Interrupt), due + TICK * 2);
    assert_eq!(
        hint.settle(due + SETTLE * 2).shown(),
        Steer::Interrupt,
        "a short gap between two commands does not change the hint"
    );
}

#[test]
fn a_finished_run_drops_the_interrupt_hint_at_once() {
    let now = Instant::now();
    let hint = SteerHint::default().observe(Some(Steer::Interrupt), now);
    assert_eq!(hint.shown(), Steer::Interrupt);
    assert_eq!(hint.observe(None, now).shown(), Steer::Queue);
}
