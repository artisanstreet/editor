use editor_aqua::sidebar::usage::view::token_count;
use editor_ui::locale::decimal;

#[test]
fn token_counts_carry_into_the_next_unit_when_rounding_reaches_it() {
    assert_eq!(token_count(999), "999 tokens");
    assert_eq!(token_count(1_250), format!("{}K tokens", decimal(1.3, 1)));
    assert_eq!(
        token_count(999_949),
        format!("{}K tokens", decimal(999.9, 1))
    );
    assert_eq!(token_count(999_960), format!("{}M tokens", decimal(1.0, 1)));
    assert_eq!(
        token_count(2_460_000),
        format!("{}M tokens", decimal(2.5, 1))
    );
}

#[test]
fn usage_is_stale_when_any_signed_in_account_was_last_read_a_minute_ago() {
    use artisan_api::EngineStatus;
    use editor_aqua::sidebar::usage::controller::stale;
    let now = 1_800_000_000_000_i64;
    let status = |second: &str, first_read: i64, second_read: i64| -> EngineStatus {
        serde_json::from_value(serde_json::json!({
            "engine": "claude",
            "install": { "state": "absent" },
            "sign_in": { "state": "signed_in" },
            "usage": { "windows": [], "read_at": first_read },
            "accounts": [{
                "id": "second",
                "sign_in": { "state": second },
                "usage": { "windows": [], "read_at": second_read },
            }],
            "models": [],
        }))
        .unwrap()
    };
    assert!(!stale(&status("signed_in", now, now - 59_000), now));
    assert!(stale(&status("signed_in", now, now - 60_000), now));
    assert!(!stale(&status("signed_out", now, now - 60_000), now));
}
