use super::*;
use serde_json::{Value, json};

#[test]
fn threads_take_the_time_of_the_last_message_the_user_sent() {
    let mut conn = Connection::open_in_memory().unwrap();
    migrate_to(&mut conn, 45, &Upgrade::of(&crate::Environment::system())).unwrap();
    for id in ["prompted", "reported", "untouched"] {
        conn.execute(
            include_str!("insert_thread.sql"),
            rusqlite::params![id, json!({"activity_seq": 1, "created_at": 10}).to_string()],
        )
        .unwrap();
    }
    let user = json!({"type": "user_message"});
    let from_agent = json!({"type": "user_message", "from_agent": "agent"});
    let from_thread =
        json!({"type": "user_message", "sender": {"thread": "other", "engine": "claude"}});
    let reply = json!({"type": "assistant_message"});
    for (id, thread, position, created_at, kind) in [
        ("first", "prompted", 1, 20, &user),
        ("second", "prompted", 2, 30, &user),
        ("reply", "prompted", 3, 40, &reply),
        ("report", "prompted", 4, 50, &from_agent),
        ("answer-question", "prompted", 5, 60, &user),
        ("handoff", "reported", 6, 70, &from_thread),
    ] {
        conn.execute(
            include_str!("insert_item.sql"),
            rusqlite::params![
                id,
                thread,
                position,
                kind["type"].as_str(),
                json!({"created_at": created_at, "kind": kind}).to_string()
            ],
        )
        .unwrap();
    }
    migrate(&mut conn, &Upgrade::of(&crate::Environment::system())).unwrap();
    for (id, expected) in [("prompted", 30), ("reported", 10), ("untouched", 10)] {
        let body: String = conn
            .query_row(include_str!("thread_body.sql"), [id], |row| row.get(0))
            .unwrap();
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["prompted_at"], expected, "{id}");
    }
}
