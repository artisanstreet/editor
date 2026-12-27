use super::*;
use serde_json::json;

#[test]
fn streamed_values_match_the_fingerprints_stored_by_earlier_versions() {
    for value in [
        Value::Null,
        json!(false),
        json!(-0.75),
        json!("path/quoted \"name\"\n世界\u{0}".repeat(1024)),
        json!({"options": {"a": true, "b": null}, "models": [1, 2, 3]}),
        json!([{"content": "z".repeat(65_536)}, {"content": "last"}]),
    ] {
        let previous = hex::encode(Sha256::digest(value.to_string()));
        assert_eq!(fingerprint(&value), previous);
    }
}
