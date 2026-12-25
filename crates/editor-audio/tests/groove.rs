use super::Detector;

#[test]
fn loud_sustained_bass_does_not_hide_the_pulse_and_silence_settles() {
    let mut detector = Detector::new(24_000);
    let mut moving = 0;
    for i in 0..24_000 * 16 {
        let t = i as f32 / 24_000.;
        let phase = t * std::f32::consts::TAU;
        let kick = (phase * 51.).sin() * (-13. * (t * 148. / 60.).fract()).exp();
        let sample = 0.8f32.mul_add(kick, 0.52 * (phase * 72.).sin()).tanh();
        if let Some(beat) = detector.sample(sample)
            && t > 10.
            && beat.energy > 0.35
        {
            moving += 1;
        }
    }
    assert!(moving > 500);
    assert!((detector.period - 40.5).abs() < 1.5);
    for _ in 0..24_000 * 2 {
        detector.sample(0.);
    }
    assert!(detector.beat.energy < 0.015);
}

#[test]
fn constant_tone_does_not_keep_the_avatar_dancing() {
    let mut detector = Detector::new(48_000);
    for i in 0..48_000 * 4 {
        detector.sample((i as f32 * 440. * std::f32::consts::TAU / 48_000.).sin());
    }
    assert!(detector.beat.energy < 0.015);
}

#[test]
fn fast_kicks_settle_to_half_time() {
    let mut detector = Detector::new(16_000);
    for i in 0..16_000 * 9 {
        let t = i as f32 / 16_000.;
        detector.sample(
            (t * 52. * std::f32::consts::TAU).sin() * (-16. * (t * 174. / 60.).fract()).exp(),
        );
    }
    assert!((detector.period - 69.).abs() < 2.);
}
