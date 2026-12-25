use super::{Coverage, Cursor, Demand};

#[test]
fn counts_never_consume_an_unseen_conversation_and_promotion_restores_omitted_settings() {
    let mut cursor = Cursor {
        requested: Demand::Conversation,
        snapshot: Some(Coverage::Workspace),
        since: Some(71),
        ..Cursor::default()
    };
    cursor.select(Demand::Activity);
    cursor.select(Demand::Conversation);
    assert_eq!(cursor.since, Some(71));
    cursor.select(Demand::Sidebar);
    assert_eq!(cursor.since, Some(71));
    cursor.since = Some(95);
    cursor.select(Demand::Activity);
    cursor.select(Demand::Sidebar);
    assert_eq!(cursor.since, Some(95));
    cursor.select(Demand::Desktop);
    assert!(cursor.needs_metadata());
    assert_eq!(cursor.since, Some(95));
}

#[test]
fn older_forges_do_not_loop_on_an_unknown_activity_view() {
    let mut cursor = Cursor {
        legacy: true,
        ..Cursor::default()
    };
    cursor.select(Demand::Activity);
    assert_eq!(cursor.scope(), Demand::Workspace);
    cursor.select(Demand::Conversation);
    assert_eq!(cursor.scope(), Demand::Conversation);
}

#[tokio::test]
async fn selecting_a_computer_bypasses_busy_background_connections_even_after_legacy_fallback() {
    use futures::FutureExt as _;
    let queue = super::BackgroundStarts(std::sync::Arc::new(tokio::sync::Semaphore::new(1)));
    let mut first = Cursor::restored(None, queue.clone());
    first.select(Demand::Sidebar);
    let occupied = first.start().now_or_never().unwrap().unwrap();

    let mut second = Cursor::restored(Some(41), queue.clone());
    second.select(Demand::Activity);
    assert!(second.start().now_or_never().is_none());
    second.select(Demand::Conversation);
    assert!(second.start().now_or_never().unwrap().is_none());
    assert!(second.needs_metadata());

    let mut older = Cursor::restored(None, queue);
    older.select(Demand::Activity);
    assert!(older.needs_fallback(false));
    older.select(Demand::Activity);
    assert!(older.start().now_or_never().is_none());
    older.select(Demand::Desktop);
    assert!(older.start().now_or_never().unwrap().is_none());
    older.select(Demand::Sidebar);
    drop(occupied);
    assert!(older.start().now_or_never().unwrap().is_some());
}
