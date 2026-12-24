use super::*;

const HERE: Spot = Spot { x: 100.0, y: 50.0 };
const THERE: Spot = Spot { x: 400.0, y: 50.0 };

#[tokio::test(start_paused = true)]
async fn remote_input_is_not_mistaken_for_the_person_at_the_computer() {
    let mut presence = Presence::default();
    presence.aim(Instant::now(), HERE);
    assert!(!presence.resumed(Instant::now()));
    assert!(!presence.pointer(Instant::now(), HERE));
    tokio::time::advance(Duration::from_millis(500)).await;
    assert!(!presence.tick(Instant::now()));
    presence.idled();
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(!presence.tick(Instant::now()));
    assert!(!presence.pointer(Instant::now(), HERE));
}

#[tokio::test(start_paused = true)]
async fn a_person_who_keeps_working_is_reported_again_and_again() {
    let mut presence = Presence::default();
    assert!(presence.resumed(Instant::now()));
    let mut reports = 0;
    for _ in 0..40 {
        tokio::time::advance(Duration::from_millis(250)).await;
        reports += u32::from(presence.tick(Instant::now()));
    }
    assert_eq!(reports, 10);
}

#[tokio::test(start_paused = true)]
async fn a_person_who_moves_the_mouse_after_the_viewer_is_noticed() {
    let mut presence = Presence::default();
    presence.aim(Instant::now(), HERE);
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(presence.pointer(Instant::now(), THERE));
}
