use rusqlite::Connection;

const CASES: &[(&str, &str, &str, &[&str])] = &[
    (
        "state/pinned_threads.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/state/pinned_threads.sql")
        ),
        "items_awaiting_position",
        &["items_thread_seq", "SCAN items\n"],
    ),
    (
        "items/running.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/items/running.sql")
        ),
        "items_live",
        &["SCAN items"],
    ),
    (
        "items/awaits_user.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/items/awaits_user.sql")
        ),
        "items_live_by_thread",
        &["items_thread_seq", "SCAN items"],
    ),
    (
        "items/by_native.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/items/by_native.sql")
        ),
        "items_native",
        &["items_thread_position", "SCAN items"],
    ),
    (
        "items/held_agent_labels.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/items/held_agent_labels.sql")
        ),
        "items_live_by_thread",
        &["items_thread_kind_position", "SCAN items"],
    ),
    (
        "items/pending_inputs_through.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/items/pending_inputs_through.sql")
        ),
        "items_pending_input",
        &["items_thread_kind_position", "SCAN items"],
    ),
    (
        "pending/running_inputs.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/pending/running_inputs.sql")
        ),
        "items_pending_input",
        &["items_thread_kind_position", "SCAN items"],
    ),
    (
        "inspector/questions.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/inspector/questions.sql")
        ),
        "items_live_by_thread",
        &["items_thread_kind_position", "SCAN items"],
    ),
    (
        "transcript/rows_backward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/transcript/rows_backward.sql")
        ),
        "items_transcript_rows",
        &["SCAN items", "SCAN work_spans", "TEMP B-TREE"],
    ),
    (
        "transcript/rows_forward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/transcript/rows_forward.sql")
        ),
        "work_spans_last",
        &["SCAN items", "SCAN work_spans", "TEMP B-TREE"],
    ),
    (
        "transcript/work_forward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/transcript/work_forward.sql")
        ),
        "items_work_spans",
        &["SCAN items", "TEMP B-TREE"],
    ),
    (
        "transcript/work_page.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/transcript/work_page.sql")
        ),
        "items_work_spans",
        &["items_thread_parent_position", "SCAN items"],
    ),
    (
        "transcript/work_rows.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/transcript/work_rows.sql")
        ),
        "items_work_spans",
        &["items_thread_parent_position", "SCAN items"],
    ),
    (
        "coordination/discovery.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/coordination/discovery.sql")
        ),
        "items_awaiting_position",
        &["items_thread_seq"],
    ),
];

fn explain(conn: &Connection, sql: &str) -> Vec<String> {
    let mut statement = conn.prepare(sql).unwrap();
    let params = rusqlite::params_from_iter(
        (0..statement.parameter_count()).map(|_| rusqlite::types::Value::Null),
    );
    statement
        .query_map(params, |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

fn assert_all_plans(conn: &Connection, stage: &str) {
    for &(name, sql, expected, forbidden) in CASES {
        let details = explain(conn, sql);
        assert!(
            details.iter().any(|detail| detail.contains(expected)),
            "{name} ({stage}) must use {expected}: {details:?}"
        );
        for banned in forbidden {
            let trimmed = banned.trim();
            assert!(
                !details.iter().any(|detail| {
                    if banned.ends_with('\n') {
                        detail == trimmed
                    } else {
                        detail.contains(trimmed)
                    }
                }),
                "{name} ({stage}) regressed to {trimmed}: {details:?}"
            );
        }
    }
}

#[test]
fn hot_item_queries_keep_partial_indexes_without_and_with_analyze() {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::schema::migrate(
        &mut conn,
        &crate::schema::Upgrade::of(&crate::Environment::system()),
    )
    .unwrap();
    conn.execute_batch(include_str!("historical_items.sql"))
        .unwrap();
    conn.execute(include_str!("waiting_items.sql"), []).unwrap();

    assert_all_plans(&conn, "without ANALYZE");

    conn.execute_batch(include_str!("analyze.sql")).unwrap();
    assert_all_plans(&conn, "with ANALYZE");
}
