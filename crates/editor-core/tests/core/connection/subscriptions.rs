use super::{Coverage, Cursor, Demand};

#[test]
fn counts_never_consume_an_unseen_conversation_and_promotion_restores_omitted_settings() {
    let mut cursor = Cursor {
        scope: Demand::Conversation,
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
    assert_eq!(cursor.scope, Demand::Workspace);
    cursor.select(Demand::Conversation);
    assert_eq!(cursor.scope, Demand::Conversation);
}
