use super::*;

#[test]
fn pausing_freezes_the_label_and_resuming_continues_from_that_angle() {
    let now = Instant::now();
    let playing = Rotation::Upright.update(true, now);
    let paused = playing.update(false, now + REVOLUTION / 4);
    let later = now + Duration::from_secs(9);
    let resumed = paused.update(false, later).update(true, later);
    assert!((resumed.angle() - TAU / 4.0).abs() < 0.001);
    let stopped = resumed.update(false, later + REVOLUTION / 2);
    let three_quarters = 0.75 * TAU;
    assert!((stopped.angle() - three_quarters).abs() < 0.001);
}
