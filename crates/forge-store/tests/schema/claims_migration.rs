use super::*;
use crate::coordination::Record;
use serde_json::json;

#[test]
fn stored_claims_are_dropped_so_the_remaining_records_still_read() {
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
    migrate(&mut conn, &Upgrade::of(&crate::Environment::system())).unwrap();
    let records: Vec<Record> = conn
        .prepare(include_str!("claims_migration/record_bodies.sql"))
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|body| crate::read::from_body(&body.unwrap()).unwrap())
        .collect();
    assert_eq!(
        records
            .iter()
            .map(|record| record.id.as_str())
            .collect::<Vec<_>>(),
        ["message-1"]
    );
    let events: Vec<String> = conn
        .prepare(include_str!("claims_migration/event_records.sql"))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(events, ["message-1"]);
}
