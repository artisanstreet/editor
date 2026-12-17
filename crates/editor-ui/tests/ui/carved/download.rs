use std::time::Duration;

use editor_ui::carved::download::{Shown, Stage, Turn};
use web_time::Instant;

const KEPT: Stage = Stage::Kept {
    used: true,
    aimed: false,
};
const AIMED: Stage = Stage::Kept {
    used: true,
    aimed: true,
};
const HALF: Duration = Duration::from_millis(125);
const FULL: Duration = Duration::from_millis(250);

#[test]
fn a_finished_download_turns_the_offer_into_a_check() {
    let start = Instant::now();
    let mut turn = Turn::resting(Stage::Offered);
    assert!(!turn.step(Stage::Offered, start, false));
    assert!(!turn.running());

    turn.step(KEPT, start, false);
    assert!(turn.running());
    turn.step(KEPT, start + HALF, false);
    let Shown {
        offer,
        percent,
        check,
        remove,
    } = turn.shown();
    assert!((offer - 0.5).abs() < 0.01 && (check - 0.5).abs() < 0.01);
    assert!(percent.abs() < f32::EPSILON && remove.abs() < f32::EPSILON);

    turn.step(KEPT, start + FULL, false);
    assert_eq!(turn.shown(), Shown::resting(KEPT));
    assert!(!turn.running());
}

#[test]
fn a_download_that_finishes_mid_swap_continues_from_what_is_on_screen() {
    let start = Instant::now();
    let mut turn = Turn::resting(Stage::Offered);
    turn.step(Stage::Arriving(0), start, false);
    turn.step(Stage::Arriving(60), start + HALF, false);
    let before = turn.shown();
    turn.step(KEPT, start + HALF, false);
    let after = turn.shown();
    assert!((before.offer - after.offer).abs() < 0.01);
    assert!((before.percent - after.percent).abs() < 0.01);
    assert!((before.check - after.check).abs() < 0.01);
    turn.step(KEPT, start + HALF + FULL, false);
    assert_eq!(turn.shown(), Shown::resting(KEPT));
}

#[test]
fn reduced_motion_swaps_at_once() {
    let start = Instant::now();
    let mut turn = Turn::resting(Stage::Offered);
    assert!(turn.step(Stage::Arriving(0), start, true));
    assert_eq!(turn.shown(), Shown::resting(Stage::Arriving(0)));
    assert!(!turn.running());
}

#[test]
fn leaving_mid_swap_brings_the_check_back_from_what_is_on_screen() {
    let start = Instant::now();
    let mut turn = Turn::resting(KEPT);
    turn.step(AIMED, start, false);
    turn.step(AIMED, start + HALF, false);
    let before = turn.shown();
    assert!((before.remove - 0.5).abs() < 0.01 && (before.check - 0.5).abs() < 0.01);
    turn.step(KEPT, start + HALF, false);
    let after = turn.shown();
    assert!((before.remove - after.remove).abs() < 0.01);
    turn.step(KEPT, start + FULL, false);
    assert_eq!(turn.shown(), Shown::resting(KEPT));
}
