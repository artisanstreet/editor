#![cfg(not(target_arch = "wasm32"))]

use editor_speech::{
    MODELS, Model,
    download::{DownloadError, RemoveError, discard, store},
};

#[tokio::test]
async fn only_publish_a_complete_verified_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let model = Model {
        bytes: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ..MODELS[0]
    };
    let path = dir.path().join(model.file);
    std::fs::write(&path, "old").unwrap();
    let receive = |bytes: &'static str| {
        store(
            model,
            dir.path().to_path_buf(),
            http::Response::new(bytes).into(),
            |_| async {},
        )
    };
    for incomplete in ["ab", "abcd"] {
        assert!(
            matches!(receive(incomplete).await, Err(DownloadError::Size { .. })),
            "wrong length must fail before publishing"
        );
    }
    assert!(
        matches!(receive("xyz").await, Err(DownloadError::Checksum { .. })),
        "corrupt content must be rejected even when the length matches"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    receive("abc").await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"abc");
}

#[test]
fn a_referral_can_move_the_mirror_but_cannot_downgrade_transport_or_supply_credentials() {
    use editor_speech::download::target;
    let model = MODELS[0].id;
    let resolve = |address: &str| target(model, format!(r#"{{"url":"{address}"}}"#).as_bytes());
    let mirror = "https://models.example.org/updated/file.gguf";
    assert_eq!(resolve(mirror).unwrap().as_str(), mirror);
    for unsafe_url in [
        "file:///etc/hosts",
        "https://user:pass@example.org/path",
        "http://example.org/path",
    ] {
        assert!(
            matches!(resolve(unsafe_url), Err(DownloadError::Unsafe { .. })),
            "unsafe model origin accepted"
        );
    }
}

#[tokio::test]
async fn deleting_a_model_keeps_the_others_and_reports_what_it_could_not_delete() {
    let dir = tempfile::tempdir().unwrap();
    let [deleted, kept, blocked] = MODELS;
    for model in [deleted, kept] {
        std::fs::write(dir.path().join(model.file), "model").unwrap();
    }
    std::fs::create_dir(dir.path().join(blocked.file)).unwrap();
    discard(deleted, dir.path()).await.unwrap();
    discard(deleted, dir.path()).await.unwrap();
    assert!(!dir.path().join(deleted.file).exists());
    assert!(dir.path().join(kept.file).exists());
    assert!(matches!(
        discard(blocked, dir.path()).await,
        Err(RemoveError::Delete { model, .. }) if model == blocked.id
    ));
}
