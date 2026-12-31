pub(super) fn assert_waiting_order(conn: &rusqlite::Connection) {
    let mut explain = conn
        .prepare(concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/pending/awaiting_user.sql")
        ))
        .expect("prepare waiting plan");
    let details = explain
        .query_map([super::WAITING_ITEMS], |row| row.get::<_, String>(3))
        .expect("explain waiting query")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("read waiting plan");
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("items_awaiting_position")),
        "the production waiting query must use its tiny ordered index: {details:?}"
    );
    assert!(
        !details.iter().any(|detail| detail.contains("TEMP B-TREE")),
        "waiting identities must not sort historical Items: {details:?}"
    );
    let pending = super::items_awaiting_user(conn).expect("load pending items");
    assert_eq!(
        pending
            .iter()
            .map(|item| item.id.0.as_str())
            .collect::<Vec<_>>(),
        ["earlier", "later"]
    );
}
