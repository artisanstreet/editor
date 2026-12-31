use super::*;
use artisan_api::{RunId, WorkSpan};

#[test]
fn stored_threads_get_their_collapsed_work_when_spans_are_first_kept() {
    let mut conn = Connection::open_in_memory().unwrap();
    migrate_to(&mut conn, 32, &Upgrade::of(&crate::Environment::system())).unwrap();
    let rows = [
        ("p1", "a", 1_u64, "user_message", None, false, None),
        ("t1", "a", 2, "tool", None, true, Some("r1")),
        ("c1", "a", 3, "tool", Some("t1"), true, Some("r2")),
        ("m1", "a", 4, "assistant_message", None, true, Some("r1")),
        ("t2", "a", 5, "tool", None, true, Some("r2")),
        ("f1", "a", 6, "assistant_message", None, false, Some("r2")),
        ("m2", "a", 7, "assistant_message", None, true, Some("r2")),
        ("b1", "b", 8, "agent", None, true, None),
        ("b2", "b", 9, "tool", None, true, None),
    ];
    for row in rows {
        conn.execute(
            include_str!("work_spans_migration/insert_root_item.sql"),
            row,
        )
        .unwrap();
    }
    migrate(&mut conn, &Upgrade::of(&crate::Environment::system())).unwrap();
    let span = |run: Option<&str>, first, last, count, worked| WorkSpan {
        run_id: run.map(RunId::from),
        first,
        last,
        count,
        worked,
    };
    let spans = |thread: &str| {
        conn.prepare(include_str!("work_spans_migration/spans.sql"))
            .unwrap()
            .query_map([thread], crate::work_spans::read)
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(
        spans("a"),
        [
            span(Some("r1"), 2, 4, 2, true),
            span(Some("r2"), 5, 5, 1, true),
            span(Some("r2"), 7, 7, 1, false),
        ]
    );
    assert_eq!(spans("b"), [span(None, 8, 9, 2, true)]);
}
