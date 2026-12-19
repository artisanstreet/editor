use super::*;
use artisan_api::{AccountId, EngineId};

fn key(account: &str, byte: u8) -> Cipher {
    Cipher::new(&Unlock {
        account_id: account.to_owned(),
        key: Secret::new(BASE64.encode([byte; 32])),
    })
    .unwrap()
}

#[test]
fn ciphertext_is_random_and_authenticates_the_account_engine_slot_and_revision() {
    let alice = key("alice", 3);
    let primary = Slot::primary(EngineId::Codex);
    let other = Slot::pooled(EngineId::Codex, AccountId::new("aabbccddeeff".to_owned())).unwrap();
    let login = Login::parse(
        EngineId::Codex,
        Secret::from(r#"{"OPENAI_API_KEY":"fixture-key"}"#),
    )
    .unwrap();
    let saved = alice.seal(&primary, 7, &login).unwrap();
    let second = alice.seal(&primary, 7, &login).unwrap();
    assert_ne!(saved, second);
    assert!(!format!("{login:?}").contains("fixture-key"));
    assert_eq!(key("alice", 3).open(&primary, 7, &saved).unwrap(), login);
    for result in [
        key("bob", 3).open(&primary, 7, &saved),
        key("alice", 9).open(&primary, 7, &saved),
        alice.open(&other, 7, &saved),
        alice.open(&Slot::primary(EngineId::Claude), 7, &saved),
        alice.open(&primary, 8, &saved),
    ] {
        assert!(matches!(
            result,
            Err(RequestError::Envelope(EnvelopeError::Cipher))
        ));
    }
    let mut altered = BASE64.decode(saved.expose()).unwrap();
    altered[12] ^= 1;
    for corrupt in [&altered[..], &altered[..9], &altered[12..]] {
        let envelope = Secret::new(BASE64.encode(corrupt));
        assert!(matches!(
            alice.open(&primary, 7, &envelope),
            Err(RequestError::Envelope(EnvelopeError::Cipher))
        ));
    }
}

#[test]
fn reading_the_catalog_rejects_invalid_pool_paths_before_any_disk_access() {
    let valid = serde_json::json!({"account_id":"alice","entries":[
        {"engine":"codex","seat":"aabbccddeeff","revision":1,"available":true,"new_property":1},
        {"engine":"opencode","seat":"primary","revision":7,"available":false}
    ]});
    let entries = serde_json::from_value::<Catalog>(valid.clone())
        .unwrap()
        .entries;
    assert_eq!(entries[0].slot.name(), "aabbccddeeff");
    for (engine, seat) in [
        ("codex", "../outside"),
        ("codex", "primary/.."),
        ("claude", "aabbccddeefg"),
        ("antigravity", "aabbccddeeff"),
        ("opencode", "aabbccddeeff"),
        ("codex", "AABBCCDDEEFF"),
    ] {
        let mut invalid = valid.clone();
        invalid["entries"][0]["seat"] = seat.into();
        invalid["entries"][0]["engine"] = engine.into();
        assert!(serde_json::from_value::<Catalog>(invalid).is_err());
    }
}
