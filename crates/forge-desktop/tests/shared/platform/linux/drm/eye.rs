use super::guess;
use artisan_api::desktop::shared::{Extent, Hotspot};

const EXTENT: Extent = Extent {
    width: 24,
    height: 24,
};

#[test]
fn the_hotspot_is_where_the_pointer_was_sent_inside_its_picture() {
    assert_eq!(
        guess((100, 50), (90, 47), EXTENT),
        Some(Hotspot { x: 10, y: 3 })
    );
}

#[test]
fn a_pointer_someone_else_moved_teaches_nothing() {
    assert_eq!(guess((100, 50), (300, 47), EXTENT), None);
    assert_eq!(guess((100, 50), (60, 47), EXTENT), None);
}
