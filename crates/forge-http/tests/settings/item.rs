use super::*;
use serde_json::json;
use sha2::{Digest as _, Sha256};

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

#[test]
fn a_computer_can_read_both_small_and_streamed_account_uploads() {
    let item = Item::Skill {
        name: "deploy".to_owned(),
    };
    for content in ["short".to_owned(), "a".repeat(262_144), "\n".repeat(80_000)] {
        let value = json!({"SKILL.md": {"content": content}, "nested": [false, null, 3]});
        let (expected, payload) = measure(&value);
        let upload = Upload {
            item: &item,
            value: payload,
        };
        let text = decompress(&compress(&upload).unwrap()).unwrap();
        let decoded: Entry = serde_json::from_str(&text).unwrap();
        assert_eq!(decoded.item, item);
        assert_eq!(decoded.value, value);
        assert_eq!(fingerprint(&decoded.value), expected);
    }
}
