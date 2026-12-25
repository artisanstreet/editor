use super::*;
use artisan_api::desktop::shared::Extent;

fn arrow(hotspot: (i32, i32)) -> Shape {
    let extent = Extent {
        width: 1,
        height: 1,
    };
    super::super::wire::capture::portray(extent, hotspot, &[1, 2, 3, 255]).unwrap()
}

#[tokio::test(start_paused = true)]
async fn the_pointer_stays_visible_when_another_display_reports_no_image() {
    let mut cursor = Cursor::default();
    cursor.enter(2, Instant::now());
    cursor.move_to(2, 5, 5);
    cursor.draw(2, Some(arrow((0, 0))));
    cursor.draw(1, None);
    assert!(cursor.shown().is_some());
    cursor.leave(2);
    cursor.enter(1, Instant::now());
    cursor.move_to(1, 4, 5);
    assert_eq!(cursor.shown().map(|(place, _)| place), Some((1, 4, 5)));
    cursor.draw(1, None);
    assert!(cursor.shown().is_none());
}

#[tokio::test(start_paused = true)]
async fn a_display_that_never_sends_the_pointer_is_asked_again() {
    let mut cursor = Cursor::default();
    cursor.enter(1, Instant::now());
    cursor.enter(2, Instant::now());
    cursor.draw(2, Some(arrow((0, 0))));
    assert!(cursor.take_silent(Instant::now()).is_empty());
    tokio::time::advance(PATIENCE).await;
    assert_eq!(cursor.take_silent(Instant::now()), [1]);
    assert_eq!(cursor.deadline(), None);
}
