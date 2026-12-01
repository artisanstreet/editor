#![expect(
    clippy::float_cmp,
    reason = "layout offsets and light levels are exact sums of fixed metrics, so equality is the contract"
)]

use super::*;

#[test]
fn changing_face_swaps_from_the_previous_icon() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    assert_eq!(
        swap.progress(now),
        None,
        "the first face appears without a swap"
    );
    swap.observe(Primary::Stop, now, false);
    let start = swap.progress(now).unwrap();
    assert_eq!((start.previous, start.progress), (Primary::Send, 0.0));
    assert!(
        swap.progress(now + DURATION / 2)
            .is_some_and(|frame| frame.progress > 0.0 && frame.progress < 1.0)
    );
    assert_eq!(swap.progress(now + DURATION), None);
}

#[test]
fn the_same_face_does_not_restart_the_swap() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    swap.observe(Primary::Stop, now, false);
    swap.observe(Primary::Stop, now + DURATION / 2, false);
    assert!(
        swap.progress(now + DURATION / 2)
            .is_some_and(|frame| frame.progress > 0.4)
    );
}

#[test]
fn reduced_motion_swaps_instantly() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, true);
    swap.observe(Primary::Stop, now, true);
    assert_eq!(swap.progress(now), None);
}

#[test]
fn layers_cross_blur_and_scale() {
    assert_eq!(Layer::incoming(0.0), Layer::outgoing(1.0));
    let start = Layer::incoming(0.0);
    assert_eq!(start.opacity, 0.0);
    assert_eq!(start.blur, BLUR);
    assert!(start.scale < 1.0);
    let end = Layer::incoming(1.0);
    assert_eq!((end.opacity, end.scale, end.blur), (1.0, 1.0, 0.0));
}

#[test]
fn the_prompt_settles_back_in_after_a_send() {
    let now = Instant::now();
    assert_eq!(settle_progress(now, now), Some(0.0));
    assert!(settle_progress(now, now + SETTLE / 2).is_some_and(|p| p > 0.5 && p < 1.0));
    assert_eq!(settle_progress(now, now + SETTLE), None);
}

#[test]
fn a_second_change_mid_swap_fades_the_half_shown_icon_from_where_it_was() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    swap.observe(Primary::Stop, now, false);
    let midway = now + DURATION / 3;
    let shown = swap.progress(midway).unwrap().incoming();
    assert!(shown.opacity > 0.0 && shown.opacity < 1.0);
    swap.observe(Primary::Continue, midway, false);
    let frame = swap.progress(midway).unwrap();
    assert_eq!(frame.previous, Primary::Stop);
    assert_eq!(frame.outgoing(), shown);
    assert_eq!(frame.incoming(), Layer::incoming(0.0));
    let later = swap.progress(midway + DURATION / 2).unwrap().outgoing();
    assert!(later.opacity < shown.opacity);
}

#[test]
fn the_button_fades_to_gold_for_an_interrupting_steer_and_back_to_blue_after() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    assert_eq!(swap.solar_level(now), 0.0);

    swap.observe(Primary::InterruptSteer, now, false);
    assert_eq!(swap.solar_level(now), 0.0);
    let rising = swap.solar_level(now + DURATION / 2);
    assert!(rising > 0.0 && rising < 1.0, "{rising}");
    assert_eq!(swap.solar_level(now + DURATION), 1.0);

    let back = now + DURATION;
    swap.observe(Primary::Send, back, false);
    assert_eq!(swap.solar_level(back), 1.0);
    let falling = swap.solar_level(back + DURATION / 2);
    assert!(falling > 0.0 && falling < 1.0, "{falling}");
    assert_eq!(swap.solar_level(back + DURATION), 0.0);
    assert!(swap.settle(back + DURATION));
    assert!(!swap.is_animating(back + DURATION));
}

#[test]
fn turning_back_mid_fade_starts_from_the_gold_already_shown() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    swap.observe(Primary::InterruptSteer, now, false);
    let halfway = now + DURATION / 2;
    let shown = swap.solar_level(halfway);
    swap.observe(Primary::Send, halfway, false);
    assert_eq!(swap.solar_level(halfway), shown);
    assert_eq!(swap.solar_level(halfway + DURATION), 0.0);
}

#[test]
fn reduced_motion_turns_the_button_gold_and_back_at_once() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, true);
    swap.observe(Primary::InterruptSteer, now, true);
    assert_eq!(swap.solar_level(now), 1.0);
    assert!(!swap.is_animating(now));
    swap.observe(Primary::Send, now, true);
    assert_eq!(swap.solar_level(now), 0.0);
}
