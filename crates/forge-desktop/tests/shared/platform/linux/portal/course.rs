use super::*;

fn live(viewers: usize) -> Course {
    let mut course = Course::new(false);
    assert_eq!(course.watched(Instant::now(), viewers), Some(Move::Ask));
    course.granted();
    course
}

async fn wait_for_deadline(course: &mut Course) -> Option<Move> {
    let deadline = course.deadline(Instant::now()).unwrap();
    tokio::time::sleep_until(deadline).await;
    course.tick(Instant::now())
}

#[tokio::test(start_paused = true)]
async fn nothing_is_shared_until_someone_needs_it() {
    let mut course = Course::new(false);
    assert_eq!(course.tick(Instant::now()), None);
    assert_eq!(course.watched(Instant::now(), 0), None);
    assert_eq!(course.used(Instant::now()), Some(Move::Ask));
    assert_eq!(course.used(Instant::now()), None);
}

#[tokio::test(start_paused = true)]
async fn sharing_ends_a_while_after_the_last_viewer_leaves() {
    let mut course = live(1);
    tokio::time::advance(LINGER * 3).await;
    assert_eq!(course.tick(Instant::now()), None);
    let left = Instant::now();
    assert_eq!(course.watched(left, 0), None);
    assert_eq!(wait_for_deadline(&mut course).await, Some(Move::Close));
    assert_eq!(left.elapsed(), LINGER);
}

#[tokio::test(start_paused = true)]
async fn stop_in_the_system_ends_sharing_for_everyone() {
    let mut course = live(2);
    assert_eq!(course.closed(Instant::now()), None);
    assert_eq!(wait_for_deadline(&mut course).await, Some(Move::ReportStop));
    assert_eq!(course.tick(Instant::now()), None);
    assert_eq!(course.phase(), Phase::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_session_closed_by_the_lock_screen_is_handed_over_and_returns() {
    for lock_first in [true, false] {
        let mut course = live(1);
        let step = if lock_first {
            assert_eq!(course.lock(true), None);
            course.closed(Instant::now())
        } else {
            assert_eq!(course.closed(Instant::now()), None);
            tokio::time::advance(Duration::from_millis(300)).await;
            course.lock(true)
        };
        assert_eq!(step, Some(Move::HandOver));
        assert_eq!(course.phase(), Phase::Shut);
        assert_eq!(course.used(Instant::now()), None);
        course.lock(false);
        assert_eq!(course.used(Instant::now()), Some(Move::Ask));
    }
}

#[tokio::test(start_paused = true)]
async fn a_session_that_survives_the_lock_screen_keeps_going() {
    let mut course = live(1);
    assert_eq!(course.lock(true), None);
    assert_eq!(course.lock(false), None);
    assert_eq!(course.phase(), Phase::Live);
}

#[tokio::test(start_paused = true)]
async fn a_session_closed_by_a_display_change_is_opened_again() {
    let mut course = live(1);
    course.rearranged(Instant::now());
    course.closed(Instant::now());
    assert_eq!(wait_for_deadline(&mut course).await, Some(Move::Ask));
}

#[tokio::test(start_paused = true)]
async fn a_declined_request_is_not_repeated_at_once_unless_invited() {
    let mut course = Course::new(false);
    course.used(Instant::now());
    course.refused(Instant::now(), Refusal::Declined);
    assert_eq!(course.used(Instant::now()), None);
    assert_eq!(course.invited(Instant::now()), Some(Move::Ask));
}
