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
        "state/changes_since.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/state/changes_since.sql")
        ),
        "items_seq",
        &["TEMP B-TREE", "SCAN items"],
    ),
    (
        "state/changes_page.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/state/changes_page.sql")
        ),
        "items_seq",
        &["TEMP B-TREE", "SCAN items"],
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
            include_str!("../../src/sql/items/waiting.sql"),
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
        "state/active_agents.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/state/active_agents.sql")
        ),
        "items_live_by_thread",
        &["items_thread_kind_position", "SCAN items"],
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
        "pending/threads.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/pending/by_sequence.sql"),
            include_str!("../../src/sql/pending/ready_inputs.sql"),
            include_str!("../../src/sql/pending/runnable_inputs.sql"),
            include_str!("../../src/sql/pending/threads.sql")
        ),
        "items_pending_inputs",
        &["items_thread_kind_position", "SCAN pending\n"],
    ),
    (
        "pending/running_inputs.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/pending/by_position.sql"),
            include_str!("../../src/sql/pending/ready_inputs.sql"),
            include_str!("../../src/sql/pending/running_inputs.sql")
        ),
        "items_pending_input",
        &["items_thread_kind_position", "SCAN items"],
    ),
    (
        "inspector/controls.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/inspector/controls.sql")
        ),
        "items_live_by_thread",
        &["items_thread_kind_position", "SCAN items"],
    ),
    (
        "entries/lane_backward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/lane_backward.sql")
        ),
        "INTEGER PRIMARY KEY",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/shape_backward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/shape_backward.sql")
        ),
        "COVERING INDEX entries_shape",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/bodies_backward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/bodies_backward.sql")
        ),
        "items_thread_position (thread_id=? AND position=?)",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/children_backward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/children_backward.sql")
        ),
        "entries_children (parent_id=? AND key>? AND key<?)",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/messages_backward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/messages_backward.sql")
        ),
        "entries_messages (target=? AND position>? AND position<?)",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/lane_forward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/lane_forward.sql")
        ),
        "INTEGER PRIMARY KEY",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/shape_forward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/shape_forward.sql")
        ),
        "COVERING INDEX entries_shape",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/bodies_forward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/bodies_forward.sql")
        ),
        "items_thread_position (thread_id=? AND position=?)",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/children_forward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/children_forward.sql")
        ),
        "entries_children (parent_id=? AND key>? AND key<?)",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "entries/messages_forward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/entries/messages_forward.sql")
        ),
        "entries_messages (target=? AND position>? AND position<?)",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "transcript/spans_backward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/transcript/spans_backward.sql")
        ),
        "PRIMARY KEY (thread_id=? AND first>? AND first<?)",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "transcript/spans_forward.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/transcript/spans_forward.sql")
        ),
        "work_spans_last (thread_id=? AND last>? AND last<?)",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "work_spans/members.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/work_spans/members.sql")
        ),
        "COVERING INDEX entries_shape",
        &["SCAN", "TEMP B-TREE"],
    ),
    (
        "daemon/working.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/daemon/working.sql")
        ),
        "items_live_by_thread",
        &["items_thread_kind_position", "SCAN items"],
    ),
    (
        "daemon/delegated.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/daemon/delegated.sql")
        ),
        "items_live_by_thread",
        &["items_thread_kind_position", "SCAN task"],
    ),
    (
        "inspector/agents.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/inspector/agents.sql")
        ),
        "runs_session (thread_id=? AND <expr>=?)",
        &["SCAN items", "items_thread_kind_position"],
    ),
    (
        "inspector/goal.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/inspector/goal.sql")
        ),
        "entries_notices",
        &["SCAN"],
    ),
    (
        "inspector/metadata.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/inspector/metadata.sql")
        ),
        "runs_thread_seq",
        &["SCAN items", "SCAN runs", "SCAN o", "SCAN e", "SCAN n"],
    ),
    (
        "state/transcript_unchanged.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/state/max_seq.sql"),
            include_str!("../../src/sql/state/transcript_unchanged.sql")
        ),
        "runs_thread_seq",
        &["SCAN items", "SCAN runs"],
    ),
    (
        "discovery.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/discovery.sql")
        ),
        "items_awaiting_position",
        &["items_thread_seq"],
    ),
    (
        "state/settled_threads.sql",
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/state/settled_threads.sql")
        ),
        "threads_settled",
        &["threads_activity", "SCAN threads\n"],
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

fn settled_threads_uses_partial_index(conn: &Connection) -> Result<Vec<String>, Vec<String>> {
    let details = explain(
        conn,
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("../../src/sql/state/settled_threads.sql")
        ),
    );
    let uses_index = details
        .iter()
        .any(|detail| detail.contains("SCAN threads USING") && detail.contains("threads_settled"));
    let falls_back = details
        .iter()
        .any(|detail| detail == "SCAN threads" || detail.contains("threads_activity"));
    if uses_index && !falls_back {
        Ok(details)
    } else {
        Err(details)
    }
}

#[test]
fn settled_threads_query_uses_partial_index_and_fails_when_dropped() {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::schema::migrate(
        &mut conn,
        &crate::schema::Upgrade::of(&crate::Environment::system()),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO projects(id, seq, body) VALUES ('p1', 1, '{\"id\":\"p1\",\"path\":\"/work\",\"name\":\"work\",\"archived\":false}')",
        [],
    )
    .unwrap();
    for i in 0..64 {
        let settled_seq = if i % 8 == 0 { 10 } else { 0 };
        conn.execute(
            "INSERT INTO threads(id, seq, body) VALUES (?1, ?2, ?3)",
            rusqlite::params![
                format!("t{i}"),
                i + 2,
                format!(
                    "{{\"id\":\"t{i}\",\"project_id\":\"p1\",\"archived\":false,\"parent_thread_id\":null,\"settled_seq\":{settled_seq},\"activity_seq\":5}}"
                ),
            ],
        )
        .unwrap();
    }

    let plan_before_analyze = settled_threads_uses_partial_index(&conn)
        .expect("settled_threads.sql must scan threads_settled before ANALYZE");
    assert!(
        plan_before_analyze
            .iter()
            .any(|detail| detail.contains("threads_settled")),
        "{plan_before_analyze:?}"
    );

    conn.execute_batch(include_str!("analyze.sql")).unwrap();
    settled_threads_uses_partial_index(&conn)
        .expect("settled_threads.sql must scan threads_settled after ANALYZE");

    conn.execute("DROP INDEX threads_settled", []).unwrap();
    let dropped_plan = settled_threads_uses_partial_index(&conn)
        .expect_err("dropping threads_settled must fail the query plan check");
    assert!(
        !dropped_plan
            .iter()
            .any(|detail| detail.contains("threads_settled")),
        "{dropped_plan:?}"
    );
}
