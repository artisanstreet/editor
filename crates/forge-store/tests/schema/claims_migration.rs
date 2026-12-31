use super::*;
use serde_json::json;

#[test]
fn upgrading_cancels_only_queued_coordination_and_preserves_user_input() {
    let mut conn = Connection::open_in_memory().unwrap();
    migrate_to(&mut conn, 36, &Upgrade::of(&crate::Environment::system())).unwrap();
    let claim = json!({"id":"claim-1","owner":"owner","project":"project","revision":1,"updated_at":10,
        "content":{"kind":"claim","resources":[],"purpose":"edit","state":"active","expires_at":99}});
    let message = json!({"id":"message-1","owner":"owner","project":"project","revision":1,"updated_at":10,
        "content":{"kind":"message","recipient":"peer","intent":"handoff","text":"hand over","state":"delivered","reply":null,"delivery_item":null}});
    for (id, kind, body) in [
        ("claim-1", "claim", &claim),
        ("message-1", "message", &message),
    ] {
        conn.execute(
            include_str!("claims_migration/insert_record.sql"),
            rusqlite::params![id, kind, body.to_string()],
        )
        .unwrap();
        conn.execute(
            include_str!("claims_migration/insert_event.sql"),
            rusqlite::params![id, kind],
        )
        .unwrap();
    }
    let inputs = [
        ("message-1", "cancelled"),
        ("coordination-watch:1", "cancelled"),
        ("coordination-receipt:1:2", "cancelled"),
        ("user-input", "running"),
    ];
    for (position, (id, _)) in inputs.iter().enumerate() {
        let body = json!({"id":id,"kind":{"type":"user_message"},"status":"running"});
        conn.execute(
            include_str!("insert_typed_item.sql"),
            rusqlite::params![id, position + 1, "running", body.to_string()],
        )
        .unwrap();
    }
    migrate(&mut conn, &Upgrade::of(&crate::Environment::system())).unwrap();
    for (id, expected) in inputs {
        let body: String = conn
            .query_row(include_str!("../../src/sql/items/by_id.sql"), [id], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["status"],
            expected
        );
    }
    let mut queued = conn
        .prepare(concat!(
            include_str!("../../src/sql/pending/by_position.sql"),
            include_str!("../../src/sql/pending/ready_inputs.sql"),
            include_str!("../../src/sql/pending/running_inputs.sql")
        ))
        .unwrap();
    let pending = queued
        .query_map(["t"], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].contains("user-input"));
    for table in ["coordination_records", "coordination_events"] {
        assert!(!conn.table_exists(None, table).unwrap());
    }
}
